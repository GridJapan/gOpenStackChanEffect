//! 1 フレームを 2 つの CPU で描く。
//!
//! 仕事を並べ、手の空いた CPU が次の 1 つを取る。光の格子や縁の絵は、それを使う帯の少し前に置く。
//! 送信に時間がかかるので、上の端の帯をできるだけ早く送り始めるため
//! 描き終えた帯は、送る形に開いて送り口の列に入れる。送信は計算の裏で進む。
use crate::fast::{words, Out, Wire};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::*};
use stackchan_core::face::Face;
use stackchan_core::light::{LightRenderer, Share};

/// 帯 1 本ぶんの画素。2 画素ずつ読むので 4 バイト境界に置く
#[repr(align(4))]
pub struct Band(pub [u16; BAND]);
const BAND: usize = 232 * 8;
/// 黒の判定の幅（画素）
const CHUNK: usize = 8;
/// 並びの中で、帯の前に済ませる仕事につける印。無しは帯
const JOB: u8 = 0x80;
/// 何本先の帯の仕事まで計算しておくか
const AHEAD: usize = 2;

pub struct Duo {
    r: Share<LightRenderer<'static>>,
    wire: Share<Wire>,
    lock: AtomicBool,
    /// 仕事の数 << 16 | 次の番号
    ticket: AtomicU32,
    count: AtomicU32,
    done: AtomicU32,
    /// 前のフレームで光っていた所。帯ごとに、CHUNK 画素を 1 ビットで表す
    lit: [[AtomicU32; 2]; 60],
    /// 最後の段の仕事の並び。JOB の印つきは光の格子、無しは帯
    list: [AtomicU8; 96],
    /// 終わった格子の仕事
    ready: AtomicU32,
    pub px: AtomicU32,
}
unsafe impl Sync for Duo {}

impl Duo {
    pub fn new(r: LightRenderer<'static>, wire: Wire) -> Self {
        Self { r: Share::new(r), wire: Share::new(wire), lock: AtomicBool::new(false), ticket: AtomicU32::new(0), count: AtomicU32::new(0), done: AtomicU32::new(0),
               lit: [const { [const { AtomicU32::new(0) }; 2] }; 60], list: [const { AtomicU8::new(0) }; 96], ready: AtomicU32::new(0), px: AtomicU32::new(0) }
    }
    pub fn wire<R>(&self, f: impl FnOnce(&mut Wire) -> R) -> R {
        while self.lock.swap(true, Acquire) {}
        let v = f(unsafe { self.wire.get() });
        self.lock.store(false, Release);
        v
    }

    /// 次の 1 枚の支度をする。前の draw が戻ったあと、描く時刻が来る前の空き時間に呼ぶ
    pub fn begin(&self, face: &Face, ms: f32, voice: f32, set: impl FnOnce(&mut LightRenderer<'static>)) {
        // もう片方の CPU は、番号を配るまで r に触らない
        let r = unsafe { self.r.get() };
        set(r);
        r.begin(face, ms, voice);
        self.px.store(0, Relaxed);
        self.ready.store(0, Relaxed);
        self.done.store(0, Relaxed);
        // 帯を上から並べ、使う仕事をその前に入れる。仕事の番号は、先に要るものほど後ろにある
        let (mut n, mut made) = (0, 0u32);
        let mut put = |v: u8| { self.list[n].store(v, Relaxed); n += 1; };
        let bands = r.bands();
        for i in 0..bands {
            for k in [i, (i + AHEAD).min(bands - 1)] {
                let deep = r.all_needs(k);
                for j in 0..r.jobs() { if (deep & !made) >> j & 1 != 0 { put(JOB | j as u8); } }
                made |= deep;
                if k == i { put(i as u8); }
                if i + AHEAD >= bands { break; }
            }
        }
        self.count.store(n as u32, Relaxed);
    }
    /// 支度した 1 枚を描く。最後の帯を列に入れたところで戻る
    pub fn draw(&self, band: &mut Band) {
        let n = self.count.load(Relaxed);
        self.ticket.store(n << 16, Release);
        while self.work(band) {}
        while self.done.load(Acquire) < n { self.wire(|w| w.pump()); }
    }
    /// 仕事を 1 つ取って片付ける。残っていなければ false
    fn work(&self, band: &mut Band) -> bool {
        let left = |t: u32| t & 0xFFFF < t >> 16;
        if !left(self.ticket.load(Relaxed)) { return false; }
        let t = self.ticket.fetch_add(1, AcqRel);
        if !left(t) { return false; }
        let r = unsafe { &*self.r.ptr() };
        // 先に要る仕事は並びの前にあるので、必ずどちらかの CPU が取っている
        let until = |want: u32| while self.ready.load(Acquire) & want != want { self.wire(|w| w.pump()); };
        match self.list[(t & 0xFFFF) as usize].load(Relaxed) {
            j if j & JOB != 0 => {
                let j = (j & !JOB) as usize;
                until(r.job_needs(j));
                r.job(j);
                self.ready.fetch_or(1 << j, Release);
                self.wire(|w| w.pump());
            }
            b => {
                until(r.band_needs(b as usize));
                self.band(r, b as usize, band);
            }
        }
        self.done.fetch_add(1, Release);
        true
    }
    fn band(&self, r: &LightRenderer<'static>, i: usize, band: &mut Band) {
        let w = r.band(i, &mut band.0).rect;
        let (n, rows) = ((w.x1 - w.x0) as usize, (w.y1 - w.y0) as usize);
        self.wire(|w| w.pump());
        // 上半分と下半分に分けて、光のある所を調べる
        let half = rows.div_ceil(2);
        let all = unsafe { core::slice::from_raw_parts(band.0.as_ptr() as *const u32, n * rows / 2) };
        let mut send = [0u32; 2];
        for (y, row) in all.chunks_exact(n / 2).enumerate() {
            let m = &mut send[(y >= half) as usize];
            for (c, p) in row.chunks_exact(CHUNK / 2).enumerate() {
                if p[0] | p[1] | p[2] | p[3] != 0 { *m |= 1 << c; }
            }
        }
        // 前に光っていて今は黒い所も、消すために送る
        for (m, old) in send.iter_mut().zip(&self.lit[i]) { let now = *m; *m |= old.swap(now, Relaxed); }
        if send == [0; 2] { return; }
        let mut buf = loop { if let Some(b) = self.wire(|w| w.try_take()) { break b; } };
        let mut o = Out::new(words(&mut buf));
        for _ in 0..4 { o.gap(); }
        let mut px = 0;
        let both = send[0] & send[1];
        for (mut m, y0, y1) in [(both, 0, rows), (send[0] & !both, 0, half), (send[1] & !both, half, rows)] {
            while m != 0 {
                let a = m.trailing_zeros() as usize;
                let len = (!(m >> a)).trailing_zeros() as usize;
                m &= !((((1u64 << len) - 1) << a) as u32);
                let (a, b) = (a * CHUNK, ((a + len) * CHUNK).min(n));
                o.window(w.x0 + a as i32, w.y0 + y0 as i32, w.x0 + b as i32, w.y0 + y1 as i32);
                for y in y0..y1 { o.pixels(&band.0[y * n + a..y * n + b]); }
                px += (b - a) * (y1 - y0);
            }
        }
        o.gap(); o.gap();
        let len = o.len();
        self.px.fetch_add(px as u32, Relaxed);
        self.wire(|w| w.send(buf, len));
    }
    /// 1 つの CPU での内訳（us）と、SIMD の答え合わせ
    #[cfg(feature = "prof")]
    pub fn prof(&self, face: &Face, ms: f32, voice: f32, band: &mut Band) {
        let r = unsafe { self.r.get() };
        let time = |f: &mut dyn FnMut()| { let t = esp_hal::time::Instant::now(); f(); t.elapsed().as_micros() };
        let a = time(&mut || { r.begin(face, ms, voice); });
        let n = r.jobs() - 16;
        let b = [0..n, n..n + 8, n + 8..n + 16].map(|g| time(&mut || for i in g.clone() { r.job(i) }));
        let c = time(&mut || for i in 0..r.bands() { r.band(i, &mut band.0); });
        let (mut far, mut diff, mut seen) = (0, 0, 0);
        for i in 0..r.bands() {
            let mut other = [0u16; BAND];
            let n = r.band(i, &mut band.0).rect.area() as usize;
            r.ring.as_mut().unwrap().plain = true;
            r.band(i, &mut other);
            r.ring.as_mut().unwrap().plain = false;
            for (&a, &b) in band.0[..n].iter().zip(&other) {
                let d = [(a >> 11, b >> 11), (a >> 5 & 63, b >> 5 & 63), (a & 31, b & 31)].map(|(a, b)| a.abs_diff(b)).into_iter().max().unwrap();
                far = far.max(d); diff += (d > 0) as u32; seen += (b != 0) as u32;
            }
        }
        esp_println::println!("始め {} 格子 {} 縁の形 {} 縁の絵 {} 帯 {} us、SIMD との違い 最大 {} 段 {} / {} 画素", a, b[0], b[1], b[2], c, far, diff, seen);
    }
    /// 2 つ目の CPU はこれを回し続ける
    pub fn help(&self) -> ! {
        let mut band = Band([0; BAND]);
        loop { if !self.work(&mut band) { core::hint::spin_loop(); } }
    }
}

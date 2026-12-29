//! 円の縁の光。細い外の輪と、その内側で波打つ光の帯。
//!
//! 帯は 3 枚の波で、赤・緑・青を角度と深さの両方で少しずつずらして重ねる。重なった所が白、端が青と橙になる。
//! 角度 x 深さの小さな絵を毎フレーム作り、円の画素へ引き伸ばす。外の輪だけは画素ごとに計算して細さを保つ。
use crate::light::{floor, sin, Share, BAYER};
use crate::{H, W};
use core::f32::consts::TAU;

/// 円の半径（画素）。この外は黒
pub const R: i32 = 116;
/// 外の輪がかかる深さ（画素）
const RIM: f32 = 3.1;
/// 外の輪の部分の画素数（4 分の 1 の円）
const RIM_LEN: usize = 740;
/// 画素の表の要素数。4 分の 1 の円の、光が届く縁の部分だけを持ち、残りは折り返す
pub const MAP_LEN: usize = 6800;
/// 外の輪の半径
const LINE_R: f32 = 114.4;
/// 1 周の分割と、深さの段（1 段 = 1 画素）
const NA: usize = 192;
const ND: usize = 44;
/// 赤と青をずらす角度（NA の目盛り）。元の動画で測ったずれ 0.16 rad にあたる
const SPLIT: usize = 5;
const RIBBONS: usize = 3;
const TURN: usize = NA / 4 * ND;
const PROF_N: usize = 256;
const PROF_STEP: f32 = 96.0;
const TONE_N: usize = 512;
const TONE_STEP: f32 = 128.0;
/// 色 1 つの最大値。light.rs と同じ細かさ
const FULL: f32 = 1984.0;

/// 縁の場面。元の動画の順に、聞いている・考えている・終わった・取り消した
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mood { #[default] Listen, Think, Done, Cancel }

/// 場面ごとの目標値。切り替えは少しずつ寄せる
#[derive(Clone, Copy)]
struct Look {
    tint: [f32; 3],
    /// 光の塊が回る速さ（rad/s）と、塊に集める強さ 0..1
    spin: f32,
    focus: f32,
    /// 帯の全体の明るさと、むらの無さ 0..1
    gain: f32,
    even: f32,
    /// 回さずに止めておく向き（rad）。負なら回す
    park: f32,
}

impl Mood {
    fn look(self) -> Look {
        match self {
            Mood::Listen => Look { tint: [0.96, 0.95, 1.16], spin: 0.35, focus: 0.0, gain: 1.0, even: 0.0, park: -1.0 },
            Mood::Think => Look { tint: [0.96, 0.95, 1.16], spin: 5.2, focus: 1.0, gain: 1.8, even: 0.06, park: -1.0 },
            Mood::Done => Look { tint: [0.17, 1.0, 0.42], spin: 0.8, focus: 0.0, gain: 0.95, even: 0.85, park: -1.0 },
            Mood::Cancel => Look { tint: [1.6, 0.20, 0.24], spin: 0.0, focus: 0.92, gain: 2.1, even: 0.05, park: 1.35 },
        }
    }
}

type Texel = (u32, u32);
/// 光がある点の印。緑の語の、計算に使わない所に立てる
const LIT: u32 = 1 << 31;
/// 角度ごとに深さの順で並べた絵。68KB あるので、置き場所は呼ぶ側が決める
pub type Tex = [[Texel; ND]; NA + 1];
pub const TEX: Tex = [[(0, 0); ND]; NA + 1];
/// 形の計算と絵の計算を分ける数。どちらも 1 つが NA / BLOCKS の角度を受け持つ
pub const BLOCKS: usize = 8;
const SPAN: usize = NA / BLOCKS;

pub struct Ring<'a> {
    /// 縁の画素を、行ごとに外から内へ並べた表。下から
    /// - 角度の端数 1/4（2 ビット）と、深さの端数 1/8（3 ビット）。
    ///   端数を合わせて 5 ビットにすると、11 ビットの色を補間しても 16 ビットに収まり、赤と青を 1 語のまま計算できる
    /// - 絵の中の位置（12 ビット）: 角度が増える向きの 角度 * ND + 深さ
    /// - 絵の中の位置（12 ビット）: 角度を折り返す向きの 深さ - 角度 * ND に、負にならないよう TURN を足したもの
    map: &'a [u32],
    /// 外の輪の部分の (角度の目盛り, 輪の濃さ)。行の始まりは rims
    rim: [(u8, u8); RIM_LEN],
    rims: [u16; R as usize],
    /// 行ごとの (表の始まり, 外の輪の画素数, 残りの画素数, 中心からいちばん外の画素まで)
    rows: [(u16, u8, u8, u8); R as usize],
    look: Look,
    turn: f32,
    level: f32,
    last: f32,
    t: f32,
    tex: &'a Share<Tex>,
    line: Share<[Texel; NA + 1]>,
    shape: Share<[[(f32, f32); RIBBONS]; NA]>,
    /// block ごとの、光がある深さの最大
    deep: [Share<usize>; BLOCKS],
    /// 角度ごとの、光がある深さ
    end: Share<[u8; NA]>,
    /// 帯の断面と明るさの表。どちらも 1.0 が 4096
    prof: [u16; PROF_N],
    tone: [u16; TONE_N],
    weight: [[u32; 3]; 3],
    #[cfg(feature = "plain")]
    pub plain: bool,
}

fn pack(c: [u16; 3]) -> Texel { (c[0] as u32 | (c[2] as u32) << 16, c[1] as u32) }

impl<'a> Ring<'a> {
    pub fn new(map: &'a mut [u32], tex: &'a mut Tex) -> Self {
        // 前に使った絵が残っていると、end より深い所に見えてしまう
        tex.iter_mut().for_each(|c| c.fill((0, 0)));
        let mut rows = [(0u16, 0u8, 0u8, 0u8); R as usize];
        let (mut rim, mut rims) = ([(0u8, 0u8); RIM_LEN], [0u16; R as usize]);
        let (mut at, mut at_rim) = (0, 0);
        for y in 0..R {
            let (from, mut n_rim, mut rest, mut out) = (at, 0, 0, 0);
            rims[y as usize] = at_rim as u16;
            for x in (0..R).rev() {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = R as f32 - libm::sqrtf(fx * fx + fy * fy);
                if d <= 0.0 { continue; }
                out = out.max(x as u8 + 1);
                if d >= (ND - 1) as f32 { break; } // 深さの隣の段も読む
                let a = (libm::atan2f(fy, fx) / TAU * (NA * 4) as f32) as u32;
                let (a, fa, deep) = (a >> 2, a & 3, (d * 8.0) as u32);
                let (deep, fd) = (deep >> 3, deep & 7);
                if d < RIM {
                    let e = d - (R as f32 - LINE_R);
                    rim[at_rim] = (a as u8, (libm::expf(-e * e * 1.9) * 16.0) as u8);
                    (n_rim, at_rim) = (n_rim + 1, at_rim + 1);
                } else { rest += 1 }
                map[at] = fa | fd << 2 | (a * ND as u32 + deep) << 5 | (TURN as u32 + deep - a * ND as u32) << 17;
                at += 1;
            }
            rows[y as usize] = (from as u16, n_rim, rest, out);
        }
        Self {
            map, rows, look: Mood::Listen.look(), turn: 0.0, level: 0.0, last: f32::NAN, t: 0.0,
            tex: Share::from_mut(tex), line: Share::new([(0, 0); NA + 1]), shape: Share::new([[(0.0, 0.0); RIBBONS]; NA]),
            deep: core::array::from_fn(|_| Share::new(0)), end: Share::new([0; NA]), rim, rims, weight: [[0; 3]; 3],
            #[cfg(feature = "plain")]
            plain: false,
            prof: core::array::from_fn(|i| (profile(i as f32 / PROF_STEP) * 4096.0) as u16),
            tone: core::array::from_fn(|i| ((1.0 - libm::expf(-1.55 * i as f32 / TONE_STEP)) * FULL) as u16),
        }
    }

    /// 円の左右の端。y は画面の行
    pub fn half_width(y: i32) -> i32 {
        let dy = if y >= H / 2 { y - H / 2 } else { H / 2 - 1 - y };
        if dy >= R { return 0; }
        libm::ceilf(libm::sqrtf((R * R - dy * dy) as f32)) as i32
    }

    /// 次のフレームの時刻と場面を決める。このあと shape(0..BLOCKS)、paint(0..BLOCKS) の順に呼ぶ
    pub fn begin(&mut self, ms: f32, voice: f32, mood: Mood) {
        let t = ms / 1000.0;
        let dt = if self.last.is_nan() || t < self.last { 0.0 } else { (t - self.last).min(0.1) };
        self.last = t;
        let (to, k) = (mood.look(), (dt * 6.0).min(1.0));
        let near = |a: &mut f32, b: f32| *a += (b - *a) * k;
        for i in 0..3 { near(&mut self.look.tint[i], to.tint[i]); }
        near(&mut self.look.spin, to.spin); near(&mut self.look.focus, to.focus);
        near(&mut self.look.gain, to.gain); near(&mut self.look.even, to.even);
        self.level += (voice - self.level) * (dt * if voice > self.level { 9.0 } else { 3.5 }).min(1.0);
        let l = self.look;
        self.turn = (self.turn + l.spin * dt) % TAU;
        if to.park >= 0.0 {
            let x = (to.park + 0.18 * sin(t * 1.7) - self.turn) / TAU + 0.5;
            self.turn = (self.turn + (x - floor(x) - 0.5) * TAU * k + TAU) % TAU;
        }
        self.t = t;
        // 端に出る色を、純粋な赤と青ではなく橙と青にする。3 つ重なれば白のまま
        const MIX: [[f32; 3]; 3] = [[0.86, 0.08, 0.06], [0.31, 0.44, 0.25], [0.10, 0.10, 0.80]];
        for (w, (m, t)) in self.weight.iter_mut().zip(MIX.iter().zip(&self.look.tint)) {
            for (w, m) in w.iter_mut().zip(m) { *w = (m * t * TONE_STEP * 64.0) as u32; }
        }
    }

    /// 帯ごとの深さ（画素の逆数）と明るさ。角度の関数。違う block は同時に呼んでよい
    pub fn shape(&self, block: usize) {
        let (l, t, loud) = (self.look, self.t, self.level);
        // block ごとに書く範囲が重ならない
        let (shape, line) = unsafe { (self.shape.get(), self.line.get()) };
        for a in block * SPAN..(block + 1) * SPAN {
            let th = a as f32 * (TAU / NA as f32);
            let u = th - self.turn;
            // 考えているときの光の塊。先頭が太く、後ろへ尾を引く
            let tail = { let x = u / TAU; 1.0 - (x - floor(x)) };
            let comet = {
                let head = if tail < 1.0 / 7.0 { tail * 7.0 } else { 1.0 };
                let c = pos(1.0 - tail * 1.55);
                c * c * head * head * (3.0 - 2.0 * head) * 1.35
            };
            for (i, s) in shape[a].iter_mut().enumerate() {
                let p = i as f32 * 2.1;
                let n = 2.0 + i as f32;
                let dir = if i == 1 { -1.0 } else { 1.0 };
                // 深さの山。半周ごとの山を細かい波で崩し、谷をとがらせる
                let w = 0.5 + 0.5 * sin(n * th - dir * t * (0.75 + 0.2 * i as f32) + p + 0.7 * sin(th + t * 0.5 + p));
                let v = 0.5 + 0.5 * sin(3.0 * th + dir * t * 1.3 + p * 1.7);
                let hump = w * (0.62 + 0.38 * v);
                let quiet = 3.5 + 6.0 * hump;
                let d = quiet + loud * (2.0 + 20.0 * hump);
                let d = d + (6.0 + 15.0 * comet - d) * l.focus * 0.85;
                let d = d + (7.0 + 2.0 * w - d) * l.even * (1.0 - l.focus);
                // 明るさのむら。暗い所では外の輪だけが残る
                let g = 0.5 + 0.5 * sin(u + p * 1.3 + 0.9 * sin(2.0 * th - t * 0.6 + p));
                let g = pos(g * 1.75 - 0.62) * (0.20 + 0.80 * w);
                let g = g * (0.95 + 0.35 * loud);
                let g = g + (0.8 - g) * l.even;
                let g = g * (1.0 - l.focus * (1.0 - 1.35 * comet));
                *s = (recip(d), g * l.gain);
            }
            // 外の輪の色。帯より弱い、虹がかった白
            let g = (0.34 + 0.22 * sin(u * 2.0 + 1.0) + 0.16 * sin(3.0 * th + t)) * (1.0 - 0.45 * l.focus) + 0.25 * l.even + 0.12 * loud;
            let g = if g < 0.10 { 0.10 } else { g };
            let hue = 2.0 * th - t * 0.7;
            let c = [g * (1.0 + 0.45 * sin(hue)), g * (0.92 + 0.10 * sin(hue + 2.0)), g * (1.05 + 0.45 * sin(hue + 3.1))];
            // 濃さと端数を掛けても 16 ビットに収まるよう、9 ビットにしておく
            line[a] = pack(core::array::from_fn(|i| self.toned(c[i] * l.tint[i] * 1.5) >> 2));
        }
        if block == 0 { unsafe { (*self.line.ptr())[NA] = line[0]; } }
    }

    /// 帯の絵。違う block は同時に呼んでよい
    #[inline(never)]
    #[cfg_attr(target_arch = "xtensa", link_section = ".rwtext")]
    pub fn paint(&self, block: usize) {
        // 青は深く、赤は浅い
        const REACH: [f32; 3] = [1.0 / 0.88, 1.0, 1.0 / 1.15];
        let shape = unsafe { &*self.shape.ptr() };
        let w = &self.weight;
        let first = block * SPAN;
        // 角度 1 つおきに計算し、間は両隣の平均で埋める。最後の 1 つは次の block の分で、平均にだけ使う
        let mut pair = [[(0, 0); ND]; 2];
        let mut ends = [0usize; 2];
        let mut deep = 0;
        for i in 0..=SPAN / 2 {
            let a = (first + i * 2) % NA;
            // 赤は後ろ側、青は進む側の形を使う
            let from = [(a + NA - SPLIT) % NA, a, (a + SPLIT) % NA];
            // (断面の表を進む幅 1/65536, 明るさ 1/4096)。暗い帯は幅 0・明るさ 0 で素通しにする
            let mut k = [[(0u32, 0u32); RIBBONS]; 3];
            for c in 0..3 {
                for (k, &(inv, g)) in k[c].iter_mut().zip(&shape[from[c]]) {
                    if g > 0.0 { *k = unsafe { ((PROF_STEP * 65536.0 * REACH[c] * inv).to_int_unchecked::<i32>() as u32, (g * (1.35 * 4096.0)).to_int_unchecked::<i32>() as u32) }; }
                }
            }
            // 色ごとに 3 枚の帯を足す。断面の表が 0 になる所で止める
            let mut sum = [[0u32; ND]; 3];
            let mut n = 0;
            for c in 0..3 { for &(step, g) in &k[c] {
                if g == 0 { continue; }
                let end = (((PROF_N as u32 - 1) << 16) / step + 1).min(ND as u32) as usize;
                if end > n { n = end; }
                let mut q = 0;
                for v in &mut sum[c][..end] {
                    // q < end * step なので表の範囲に収まる
                    *v += g * unsafe { *self.prof.get_unchecked((q >> 16) as usize) } as u32;
                    q += step;
                }
            } }
            let (this, that) = { let (x, y) = pair.split_at_mut(1); if i & 1 == 0 { (&mut x[0], &y[0]) } else { (&mut y[0], &x[0]) } };
            let [red, green, blue] = &sum;
            for (d, (((o, r), g), b)) in this[..n].iter_mut().zip(red).zip(green).zip(blue).enumerate() {
                let mut v = [r >> 12, g >> 12, b >> 12];
                if d + 6 >= ND { v = v.map(|v| v * (ND - 1 - d) as u32 / 5); }
                let f = |w: &[u32; 3]| {
                    let x = (v[0] * w[0] + v[1] * w[1] + v[2] * w[2] >> 18).min(TONE_N as u32 - 1);
                    unsafe { *self.tone.get_unchecked(x as usize) as u32 }
                };
                *o = (f(&w[0]) | f(&w[2]) << 16, f(&w[1]) | LIT);
            }
            // 画面では黒になる弱さなら、光なしとして扱う
            while n > 0 && this[n - 1].0 & 0x07FC_07FC == 0 && this[n - 1].1 & 0x07FC == 0 { n -= 1; }
            for o in &mut this[n..] { *o = (0, 0); }
            ends[i & 1] = n;
            deep = deep.max(n);
            // 角度ごとに書く範囲が block で分かれているので、同じ点を 2 度は書かない
            let write = |a: usize, n: usize, f: &dyn Fn(usize) -> Texel| {
                let (col, end) = unsafe { (&mut *(self.tex.ptr() as *mut [Texel; ND]).add(a), &mut *(self.end.ptr() as *mut u8).add(a)) };
                for (d, o) in col[..n].iter_mut().enumerate() { *o = f(d); }
                // 前のフレームの残りを消す
                for o in &mut col[n..(*end as usize).max(n)] { *o = (0, 0); }
                *end = n as u8;
                // 最後の列は最初の列と同じ。隣の角度として読む
                if a == 0 { unsafe { *(self.tex.ptr() as *mut [Texel; ND]).add(NA) = *col; } }
            };
            if i > 0 {
                write(first + i * 2 - 1, ends[0].max(ends[1]), &|d| {
                    let (p, q) = (this[d], that[d]);
                    ((p.0 >> 1 & 0x03FF_03FF) + (q.0 >> 1 & 0x03FF_03FF) + (p.0 & q.0 & 0x0001_0001), ((p.1 & 0x7FF) + (q.1 & 0x7FF) >> 1) | LIT)
                });
            }
            if i < SPAN / 2 { write(a, n, &|d| this[d]); }
        }
        unsafe { *self.deep[block].get() = deep; }
    }

    /// 計算した点の数。paint が全部終わってから読む
    pub fn texels(&self) -> u32 { unsafe { &*self.end.ptr() }.iter().map(|&n| n as u32).sum() }
    /// paint(block) が使う shape の block。赤と青をずらすぶん、両隣も要る
    pub fn paint_needs(block: usize) -> u32 { 1 << (block + BLOCKS - 1) % BLOCKS | 1 << block | 1 << (block + 1) % BLOCKS }
    /// 行を塗るのに使う paint の block
    pub fn row_needs(&self, y: i32) -> u32 {
        let (dy, low) = if y >= H / 2 { (y - H / 2, true) } else { (H / 2 - 1 - y, false) };
        if dy >= R { return 0; }
        let (at, rim, rest, _) = self.rows[dy as usize];
        let mut m = 0;
        for &v in &self.map[at as usize..][..rim as usize + rest as usize] {
            let a = (v >> 5 & 0xFFF) as usize / ND;
            let (l, r) = if low { (NA / 2 - 1 - a, a) } else { (NA / 2 + a, NA - 1 - a) };
            for a in [l, l + 1, r, (r + 1) % NA] { m |= 1 << a / SPAN; }
        }
        m
    }

    fn toned(&self, x: f32) -> u16 {
        self.tone[((if x > 0.0 { x } else { 0.0 } * TONE_STEP) as usize).min(TONE_N - 1)]
    }

    /// 1 行に足す。x0 は line の左端。line は円の幅をすべて含むこと。光を足した画素の数を返す
    /// blocks は、この行のために終えてある paint
    pub fn add(&self, y: i32, x0: i32, tick: u32, blocks: u32, line: &mut [u16]) -> u32 {
        let (dy, low) = if y >= H / 2 { (y - H / 2, true) } else { (H / 2 - 1 - y, false) };
        if dy >= R { return 0; }
        let (at, rim, rest, edge) = self.rows[dy as usize];
        let (at, rim) = (at as usize, rim as usize);
        // これより深い所には光が無い
        let depth = (0..BLOCKS).filter(|b| blocks >> b & 1 != 0).map(|b| unsafe { *self.deep[b].ptr() }).max().unwrap_or(0).max(RIM as usize + 1); // 外の輪はいつも出す
        let inner = R - depth as i32 - 1;
        let hole = if dy < inner { root((inner * inner - dy * dy) as f32) as i32 } else { 0 };
        let edge = edge as i32;
        let n = (rim + rest as usize).min((edge - hole).max(0) as usize);
        let rim = rim.min(n);
        let map = &self.map[at..at + n];
        // ちらしの値を、足すだけの形にしておく
        let dither: [(u32, u32); 8] = BAYER[((y as u32).wrapping_add(tick * 3) & 7) as usize].map(|q| { let q = q as u32; (q << 5 | q << 21, q << 4) });
        let rims = &self.rim[self.rims[dy as usize] as usize..][..rim];
        match low {
            true => { self.side::<1, true>(NA / 2, (x0, edge, line, map, rims, &dither, tick)); self.side::<-1, false>(0, (x0, edge, line, map, rims, &dither, tick)); }
            false => { self.side::<1, false>(NA / 2, (x0, edge, line, map, rims, &dither, tick)); self.side::<-1, true>(NA, (x0, edge, line, map, rims, &dither, tick)); }
        }
        2 * n as u32
    }

    /// 行の片側を、外から内へ塗る。STEP は画素の進む向き、MIRROR は角度が減る向きの側。
    /// base は中心線の角度の目盛り
    #[inline(never)]
    #[cfg_attr(target_arch = "xtensa", link_section = ".rwtext")]
    #[allow(clippy::type_complexity)]
    fn side<const STEP: isize, const MIRROR: bool>(&self, base: usize, (x0, edge, line, map, rims, dither, tick): (i32, i32, &mut [u16], &[u32], &[(u8, u8)], &[(u32, u32); 8], u32)) {
        if map.is_empty() { return; }
        let x = if STEP < 0 { W / 2 + edge - 1 } else { W / 2 - edge };
        let last = x + STEP as i32 * (map.len() as i32 - 1);
        assert!(x.min(last) >= x0 && ((x.max(last) - x0) as usize) < line.len());
        #[cfg(target_arch = "xtensa")]
        #[cfg_attr(feature = "plain", allow(unused_variables))]
        let plain = false;
        #[cfg(all(target_arch = "xtensa", feature = "plain"))]
        let plain = self.plain;
        #[cfg(target_arch = "xtensa")]
        if !plain {
            // 表の中の位置は new で範囲に収めてあり、書く範囲は上で確かめてある
            unsafe { simd::side::<STEP, MIRROR>(self.tex.ptr() as *const Texel, &*self.line.ptr(), base, line.as_mut_ptr().offset((x - x0) as isize), (x as u32).wrapping_add(tick * 5), map, rims, dither) };
            return;
        }
        // 表の中の位置は new で範囲に収めてあり、out の範囲は上で確かめてある
        let mut out = unsafe { line.as_mut_ptr().offset((x - x0) as isize) };
        let mut col = (x as u32).wrapping_add(tick * 5);
        let tex = self.tex.ptr() as *const Texel;
        // 折り返す側の表は base - 1 - 角度 を指す
        let from = if MIRROR { tex.wrapping_add((base - 1) * ND).wrapping_sub(TURN) } else { tex.wrapping_add(base * ND) };
        let read = |m: u32| unsafe {
            let p = from.wrapping_add(if MIRROR { m >> 17 } else { m >> 5 & 0xFFF } as usize);
            let (a, c) = (*p, *p.add(ND));
            if (a.1 | c.1) == 0 { return None; }
            let (b, e) = (*p.add(1), *p.add(ND + 1));
            let (fa, fd) = (if MIRROR { !m & 3 } else { m & 3 }, m >> 2 & 7);
            let f = |a: u32, b: u32, c: u32, e: u32| {
                let u = (a << 3).wrapping_add(b.wrapping_sub(a).wrapping_mul(fd));
                let v = (c << 3).wrapping_add(e.wrapping_sub(c).wrapping_mul(fd));
                (u << 2).wrapping_add(v.wrapping_sub(u).wrapping_mul(fa))
            };
            Some((f(a.0, b.0, c.0, e.0), f(a.1, b.1, c.1, e.1)))
        };
        let mut put = |c: Option<(u32, u32)>| unsafe {
            if let Some((rb, g)) = c {
                let q = dither.get_unchecked((col & 7) as usize);
                let (rb, g) = (rb + q.0, g.wrapping_add(q.1));
                let o = *out;
                *out = if o == 0 { ((rb & 0xF800) | (g >> 5 & 0x07E0) | rb >> 27) as u16 } else { add(o, rb, g) };
            }
            out = out.wrapping_offset(STEP);
            col = col.wrapping_add(STEP as u32);
        };
        let ring = unsafe { &*self.line.ptr() };
        for (&m, &(a, w)) in map.iter().zip(rims) {
            let c = read(m).unwrap_or((0, 0));
            let (at, fa, w) = if MIRROR { (base - 1 - a as usize, !m & 3, w as u32) } else { (base + a as usize, m & 3, w as u32) };
            let (l, k) = (ring[at], ring[at + 1]);
            // 帯と輪の和が 1 色の上限を超えないように止める
            let top = |v: u32| v.min(FULL as u32 * 32);
            let (rb, g) = ((l.0 * (4 - fa) + k.0 * fa) * w, (l.1 * (4 - fa) + k.1 * fa) * w);
            put(Some((top((c.0 & 0xFFFF) + (rb & 0xFFFF) * 2) | top((c.0 >> 16) + (rb >> 16) * 2) << 16, top((c.1 & 0xFFFF) + g * 2))));
        }
        for &m in &map[rims.len()..] { put(read(m)); }
    }
}

fn pos(x: f32) -> f32 { if x > 0.0 { x } else { 0.0 } }

/// 先に描いた光に足して、上限で止める
#[inline(always)]
fn add(o: u16, rb: u32, g: u32) -> u16 {
    let o = o as u32;
    let (r, g, b) = ((rb >> 11 & 31) + (o >> 11), (g >> 10 & 63) + (o >> 5 & 63), (rb >> 27) + (o & 31));
    (r.min(31) << 11 | g.min(63) << 5 | b.min(31)) as u16
}

/// 平方根。少しだけ小さめに出る。libm の sqrtf は実機では遅い
#[inline(always)]
fn root(x: f32) -> f32 {
    let y = f32::from_bits(0x5F37_59DF - (x.to_bits() >> 1));
    let y = y * (1.5 - 0.5 * x * y * y);
    x * y
}

/// 正の値の逆数。実機では割り算が遅い関数の呼び出しになるので、近い値から 2 回寄せる
#[inline(always)]
fn recip(x: f32) -> f32 {
    let y = f32::from_bits(0x7EF3_11C7 - x.to_bits());
    let y = y * (2.0 - x * y);
    y * (2.0 - x * y)
}

/// 帯の断面。q は帯の深さを 1 とした位置。縁ぎわは薄く、内側の端がいちばん明るく、その先はやわらかく消える
fn profile(q: f32) -> f32 {
    if q < 1.0 {
        let s = ((q - 0.08) / 0.80).clamp(0.0, 1.0);
        0.07 + 0.93 * s * s * (3.0 - 2.0 * s)
    } else {
        let x = q - 1.0;
        let fade = (1.0 - x / 1.6).max(0.0);
        (0.40 * libm::expf(-x * 12.0) + 0.60 * libm::expf(-x * 3.4)) * fade
    }
}

/// ESP32-S3 の 16 バイト命令で縁を塗る。答えは side の普通の計算と 1 段以内で一致する
#[cfg(target_arch = "xtensa")]
mod simd {
    use super::*;
    use core::arch::asm;
    use core::mem::MaybeUninit;

    #[repr(align(16))]
    struct A<T>(T);
    /// 4 点の重み。前の 8 つが手前の角度、後ろの 8 つが次の角度。番号は角度の端数 | 深さの端数 << 2。
    /// 後ろの 32 個は、角度を折り返す向き
    #[link_section = ".data"]
    static WEIGHTS: A<[[u16; 16]; 64]> = {
        let mut t = [[0; 16]; 64];
        let mut i = 0;
        while i < 64 {
            let (fa, fd) = (if i < 32 { i as u16 & 3 } else { 3 - (i as u16 & 3) }, i as u16 >> 2 & 7);
            let mut k = 0;
            while k < 16 {
                t[i][k] = (if k < 8 { 4 - fa } else { fa }) * (if k & 4 == 0 { 8 - fd } else { fd });
                k += 1;
            }
            i += 1;
        }
        A(t)
    };
    /// 赤・緑を残す印と、RGB565 の場所へ動かす掛け算（あとで 10 ビット右へずらす）
    #[link_section = ".data"]
    static PACK: A<[[u16; 8]; 4]> = A([[0x7C00; 8], [2048; 8], [0x7E00; 8], [64; 8]]);
    /// 1 画素の途中の値。[赤, 青, 緑, 使わない] の 2 組で、足すと色になる
    type Half = [u32; 2];
    const MAX: usize = R as usize / 8 * 8 + 8;

    #[inline(never)]
    #[link_section = ".rwtext"]
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn side<const STEP: isize, const MIRROR: bool>(tex: *const Texel, ring: &[Texel; NA + 1], base: usize, mut out: *mut u16, col: u32, map: &[u32], rims: &[(u8, u8)], dither: &[(u32, u32); 8]) {
        let mut part = MaybeUninit::<A<[[Half; 2]; MAX]>>::uninit();
        let mut done = MaybeUninit::<A<[u16; MAX]>>::uninit();
        let (part, done) = (part.as_mut_ptr() as *mut [Half; 2], done.as_mut_ptr() as *mut u16);
        let from = if MIRROR { tex.wrapping_add((base - 1) * ND).wrapping_sub(TURN) } else { tex.wrapping_add(base * ND) };
        let weights = WEIGHTS.0.as_ptr().add(if MIRROR { 32 } else { 0 });
        macro_rules! gather { ($at:literal) => { asm!(
            "ssai 1", // 16 ビットの符号つきの足し算に収まるよう、半分にする
            "loopnez {n}, 2f",
            "l32i {m}, {map}, 0",
            "addi {map}, {map}, 4",
            concat!("extui {p}, {m}, ", $at, ", 12"),
            "extui {w}, {m}, 0, 5",
            "addx8 {p}, {p}, {from}",
            "slli {w}, {w}, 5",
            "add {w}, {w}, {weights}",
            "ee.vld.l.64.ip q0, {p}, 8",
            "ee.vld.128.ip q2, {w}, 16",
            "ee.vld.h.64.ip q0, {p}, {skip}",
            "ee.vld.128.ip q3, {w}, 0",
            "ee.vld.l.64.ip q1, {p}, 8",
            "ee.vmul.u16 q0, q0, q2",
            "ee.vld.h.64.ip q1, {p}, 0",
            "ee.vmul.u16 q1, q1, q3",
            "ee.vadds.s16 q0, q0, q1",
            "ee.vst.128.ip q0, {to}, 16",
            "2:",
            n = inout(reg) map.len() => _, map = inout(reg) map.as_ptr() => _, to = inout(reg) part => _,
            m = out(reg) _, p = out(reg) _, w = out(reg) _,
            from = in(reg) from, weights = in(reg) weights, skip = const ND * 8 - 8, options(nostack)) } }
        if MIRROR { gather!("17") } else { gather!("5") }

        // 外の輪を足す。上限で止まる足し算なので、明るすぎても色は回らない
        for (i, (&m, &(a, w))) in map.iter().zip(rims).enumerate() {
            if w == 0 { continue; }
            let (at, fa) = if MIRROR { (base - 1 - a as usize, !m & 3) } else { (base + a as usize, m & 3) };
            let (l, k) = (ring.get_unchecked(at), ring.get_unchecked(at + 1));
            let w = w as u32;
            let add = [(l.0 * (4 - fa) + k.0 * fa) * w, (l.1 * (4 - fa) + k.1 * fa) * w];
            let add = A(add);
            asm!("ee.zero.q q1", "ee.vld.l.64.ip q1, {a}, 0", "ee.vld.128.ip q0, {t}, 0", "ee.vadds.s16 q0, q0, q1", "ee.vst.128.ip q0, {t}, 0",
                 a = in(reg) &add, t = in(reg) part.add(i), options(nostack));
        }

        // 8 画素ずつ、ちらしを足して RGB565 にまとめる
        let mut grain = A([[0u16; 8]; 2]);
        for i in 0..8 {
            let d = dither.get_unchecked(col.wrapping_add((i as isize * STEP) as u32) as usize & 7);
            grain.0[0][i] = (d.0 >> 1) as u16;
            grain.0[1][i] = (d.1 >> 1) as u16;
        }
        asm!(
            "ssai 10",
            "loopnez {n}, 2f",
            // 2 画素ずつ、2 組の途中の値を足す
            "ee.vld.l.64.ip q0, {s}, 8", "ee.vld.l.64.ip q4, {s}, 8", "ee.vld.h.64.ip q0, {s}, 8", "ee.vld.h.64.ip q4, {s}, 8",
            "ee.vld.l.64.ip q1, {s}, 8", "ee.vadds.s16 q0, q0, q4",
            "ee.vld.l.64.ip q4, {s}, 8", "ee.vld.h.64.ip q1, {s}, 8", "ee.vld.h.64.ip q4, {s}, 8",
            "ee.vld.l.64.ip q2, {s}, 8", "ee.vadds.s16 q1, q1, q4",
            "ee.vld.l.64.ip q4, {s}, 8", "ee.vld.h.64.ip q2, {s}, 8", "ee.vld.h.64.ip q4, {s}, 8",
            "ee.vld.l.64.ip q3, {s}, 8", "ee.vadds.s16 q2, q2, q4",
            "ee.vld.l.64.ip q4, {s}, 8", "ee.vld.h.64.ip q3, {s}, 8", "ee.vld.h.64.ip q4, {s}, 8",
            "ee.vadds.s16 q3, q3, q4",
            // 色ごとに並べ直す: q0 = 赤、q2 = 緑、q1 = 青
            "ee.vunzip.16 q0, q1", "ee.vunzip.16 q2, q3", "ee.vunzip.16 q0, q2", "ee.vunzip.16 q1, q3",
            "ee.vld.128.ip q4, {g}, 16", "ee.vld.128.ip q5, {g}, -16",
            "ee.vadds.s16 q0, q0, q4", "ee.vadds.s16 q1, q1, q4", "ee.vadds.s16 q2, q2, q5",
            "ee.vld.128.ip q4, {k}, 16", "ee.vld.128.ip q5, {k}, 16", "ee.vld.128.ip q6, {k}, 16", "ee.vld.128.ip q7, {k}, -48",
            "ee.andq q0, q0, q4", "ee.andq q2, q2, q6",
            "ee.vmul.u16 q0, q0, q5", "ee.vmul.u16 q2, q2, q7",
            "ee.vldbc.16 q6, {ones}",
            "ee.vmul.u16 q1, q1, q6",
            "ee.orq q0, q0, q2", "ee.orq q0, q0, q1",
            "ee.vst.128.ip q0, {d}, 16",
            "2:",
            n = inout(reg) map.len().div_ceil(8) => _, s = inout(reg) part => _, d = inout(reg) done => _,
            g = inout(reg) &grain => _, k = inout(reg) &PACK => _, ones = in(reg) &1u16, options(nostack));

        for i in 0..map.len() {
            let c = *done.add(i);
            let o = *out;
            if o == 0 { *out = c; } else if c != 0 {
                let (o, c) = (o as u32, c as u32);
                let (r, g, b) = ((o >> 11) + (c >> 11), (o >> 5 & 63) + (c >> 5 & 63), (o & 31) + (c & 31));
                *out = (r.min(31) << 11 | g.min(63) << 5 | b.min(31)) as u16;
            }
            out = out.wrapping_offset(STEP);
        }
    }
}

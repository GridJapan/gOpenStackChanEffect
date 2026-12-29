//! LCD 用の並列回路（LCD_CAM）を 1 本線のシリアルとして使い、60MHz で画面へ送る。
//!
//! 送る 1 バイトが 1 クロックで、bit0 が画素の線、bit1 が DC、bit2 が CS になる。
//! 位置の指定も画素も同じ流れに入るので、窓を分けても切れ目ができない。
//! SPI の 80MHz ではこの画面が 1 画素を 2 回書いてしまい、その下は 40MHz しか選べない。
use stackchan_core::Rect;
use esp_hal::dma::DmaTxBuf;
use esp_hal::lcd_cam::lcd::i8080::{Command, Config, I8080Transfer, I8080};
use esp_hal::lcd_cam::lcd::{ClockMode, Phase, Polarity};
use esp_hal::lcd_cam::LcdCam;
use esp_hal::time::Rate;
use esp_hal::Blocking;

pub const MHZ: u32 = 60;
/// 流れ 1 本の大きさ
pub const STREAM: usize = 30_720;
const GAP: u32 = 0x0404_0404;

/// 4 ビットを 4 バイトに開く表
const SPREAD: [u32; 16] = {
    let mut t = [0; 16];
    let mut i = 0;
    while i < 16 {
        t[i] = 0x0202_0202 | (i as u32 >> 3 & 1) | (i as u32 >> 2 & 1) << 8 | (i as u32 >> 1 & 1) << 16 | (i as u32 & 1) << 24;
        i += 1;
    }
    t
};

/// 8 ビットを 8 バイトに開く表。画素の多さに効くので、内蔵メモリに置く
#[esp_hal::ram]
static BYTES: [[u32; 2]; 256] = {
    let mut t = [[0; 2]; 256];
    let mut i = 0;
    while i < 256 { t[i] = [SPREAD[i >> 4], SPREAD[i & 15]]; i += 1; }
    t
};

/// 流れを組み立てる。4 クロックを 1 語で書く
pub struct Out<'a> { to: &'a mut [u32], at: usize }

impl<'a> Out<'a> {
    pub fn new(to: &'a mut [u32]) -> Self { Self { to, at: 0 } }
    pub fn len(&self) -> usize { self.at * 4 }
    fn word(&mut self, w: u32) { self.to[self.at] = w; self.at += 1; }
    pub fn gap(&mut self) { self.word(GAP); }
    fn byte(&mut self, v: u8, dc: bool) {
        for n in [v >> 4, v & 15] { self.word(SPREAD[n as usize] & if dc { !0 } else { 0x0101_0101 }); }
    }
    pub fn cmd(&mut self, c: u8, d: &[u8]) {
        self.byte(c, false);
        for &v in d { self.byte(v, true); }
    }
    pub fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let be = |a: i32, b: i32| [(a >> 8) as u8, a as u8, (b >> 8) as u8, b as u8];
        self.gap(); self.cmd(0x2A, &be(x0, x1 - 1));
        self.gap(); self.cmd(0x2B, &be(y0, y1 - 1));
        self.gap(); self.byte(0x2C, false);
    }
    pub fn pixels(&mut self, px: &[u16]) {
        let to = self.to[self.at..self.at + px.len() * 4].as_mut_ptr();
        if px.len() % 2 == 0 && to as usize % 8 == 0 && !px.is_empty() {
            unsafe { spread(px.as_ptr(), to, px.len() / 2) };
            self.at += px.len() * 4;
        } else { self.pixels_plain(px) }
    }
    /// 1 画素ずつ開く。spread の答え合わせにも使う
    pub fn pixels_plain(&mut self, px: &[u16]) {
        let to = &mut self.to[self.at..self.at + px.len() * 4];
        for (o, &p) in to.chunks_exact_mut(4).zip(px) {
            let (h, l) = (BYTES[(p >> 8) as usize], BYTES[(p & 255) as usize]);
            (o[0], o[1], o[2], o[3]) = (h[0], h[1], l[0], l[1]);
        }
        self.at += px.len() * 4;
    }
}

#[repr(align(16))]
struct Lanes([[u8; 16]; 2]);
#[esp_hal::ram]
static LANES: Lanes = Lanes([[128, 64, 32, 16, 8, 4, 2, 1, 128, 64, 32, 16, 8, 4, 2, 1], [2; 16]]);

/// 2 画素を 32 バイトに開くのを pairs 回。1 ビットを 1 バイトにして、DC の印（2）を足す
///
/// # Safety
/// to は 8 バイト境界で、pairs * 32 バイト書けること
#[esp_hal::ram]
#[inline(never)]
unsafe fn spread(px: *const u16, to: *mut u32, pairs: usize) {
    core::arch::asm!(
        "ee.vld.128.ip q6, {k}, 16",
        "ee.vld.128.ip q7, {k}, 0",
        "loopnez {n}, 2f",
        "ee.vldbc.16.ip q0, {s}, 2",
        "ee.vldbc.16.ip q1, {s}, 2",
        "ee.vunzip.8 q0, q1", // q0 = 下位バイト x8 を 2 画素ぶん、q1 = 上位バイト
        "ee.andq q2, q1, q6",
        "ee.andq q3, q0, q6",
        "ee.vcmp.eq.s8 q2, q2, q6",
        "ee.vcmp.eq.s8 q3, q3, q6",
        "ee.vsubs.s8 q2, q7, q2", // 立っていれば 2 - (-1) = 3
        "ee.vsubs.s8 q3, q7, q3",
        "ee.vst.l.64.ip q2, {d}, 8",
        "ee.vst.l.64.ip q3, {d}, 8",
        "ee.vst.h.64.ip q2, {d}, 8",
        "ee.vst.h.64.ip q3, {d}, 8",
        "2:",
        n = inout(reg) pairs => _, s = inout(reg) px => _, d = inout(reg) to => _, k = inout(reg) LANES.0.as_ptr() => _,
        options(nostack));
}

type Bus = I8080<'static, Blocking>;
enum Link { Idle(Bus), Busy(I8080Transfer<'static, DmaTxBuf, Blocking>), Moving }

const STREAMS: usize = 3;
/// 送り口。空いた流れを貸し出し、満たされたものを順に送る
pub struct Wire { link: Link, free: [Option<DmaTxBuf>; STREAMS], queue: [Option<(DmaTxBuf, usize)>; STREAMS] }

impl Wire {
    pub fn steal(mhz: u32) -> Self {
        use esp_hal::peripherals::*;
        let c = Config::default().with_frequency(Rate::from_mhz(mhz)).with_clock_mode(ClockMode { polarity: Polarity::IdleLow, phase: Phase::ShiftLow });
        let bus = unsafe {
            I8080::new(LcdCam::new(LCD_CAM::steal()).lcd, DMA_CH1::steal(), c).unwrap()
                .with_wrx(GPIO36::steal()).with_data0(GPIO37::steal()).with_data1(GPIO35::steal()).with_data2(GPIO3::steal())
        };
        Wire { link: Link::Idle(bus), free: [esp_hal::dma_tx_buffer!(STREAM).ok(), esp_hal::dma_tx_buffer!(STREAM).ok(), esp_hal::dma_tx_buffer!(STREAM).ok()], queue: [const { None }; STREAMS] }
    }
    /// 送り終わった流れを空きに戻し、待っている次の流れを送り始める。何度呼んでもよい
    pub fn pump(&mut self) {
        if let Link::Busy(t) = &self.link {
            if !t.is_done() { return; }
            let Link::Busy(t) = core::mem::replace(&mut self.link, Link::Moving) else { unreachable!() };
            let (e, bus, buf) = t.wait();
            e.unwrap();
            *self.free.iter_mut().find(|f| f.is_none()).unwrap() = Some(buf);
            self.link = Link::Idle(bus);
        }
        let Some((mut buf, bytes)) = self.queue[0].take() else { return };
        self.queue.rotate_left(1);
        buf.set_length(bytes);
        let Link::Idle(bus) = core::mem::replace(&mut self.link, Link::Moving) else { unreachable!() };
        match bus.send(Command::<u8>::None, 0, buf) {
            Ok(t) => self.link = Link::Busy(t),
            Err((e, ..)) => panic!("送信 {:?}", e),
        }
    }
    pub fn try_take(&mut self) -> Option<DmaTxBuf> {
        self.pump();
        self.free.iter_mut().find_map(|f| f.take())
    }
    pub fn send(&mut self, buf: DmaTxBuf, bytes: usize) {
        *self.queue.iter_mut().find(|q| q.is_none()).unwrap() = Some((buf, bytes));
        self.pump();
    }
    pub fn idle(&mut self) -> bool {
        self.pump();
        matches!(self.link, Link::Idle(_))
    }
    pub fn wait(&mut self) { while !self.idle() {} }
    /// 命令だけを送って待つ
    pub fn cmd(&mut self, c: u8, d: &[u8]) {
        self.wait();
        let mut b = self.try_take().unwrap();
        let mut o = Out::new(words(&mut b));
        for _ in 0..8 { o.gap(); }
        o.cmd(c, d);
        o.gap(); o.gap();
        let n = o.len();
        self.send(b, n);
        self.wait();
    }
    /// 矩形 1 つを送って待つ
    pub fn put(&mut self, r: Rect, px: &[u16]) {
        self.wait();
        let mut b = self.try_take().unwrap();
        let mut o = Out::new(words(&mut b));
        for _ in 0..4 { o.gap(); }
        o.window(r.x0, r.y0, r.x1, r.y1);
        o.pixels(px);
        o.gap(); o.gap();
        let n = o.len();
        self.send(b, n);
        self.wait();
    }
}

pub fn words(b: &mut DmaTxBuf) -> &mut [u32] {
    let s = b.as_mut_slice();
    unsafe { core::slice::from_raw_parts_mut(s.as_mut_ptr() as *mut u32, s.len() / 4) }
}


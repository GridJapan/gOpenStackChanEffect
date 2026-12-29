//! 揺らめく光の顔を、スタックちゃん本体の画面で動かして速さを測る。
//! 首のサーボ・音・無線には触らない。電源と画面の立ち上げ順は公式ファームウェアの stackchan.cc と同じ
#![no_std]
#![no_main]
#![feature(asm_experimental_arch)]

mod duo;
mod fast;
mod font;
mod world;

use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::gpio::{Flex, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::psram::{Psram, PsramConfig};
use esp_hal::spi::master::{Config as SpiConfig, Spi};
use esp_hal::peripherals::{GPIO3, GPIO35, GPIO36, GPIO37, SPI3};
use esp_hal::spi::Mode;
use esp_hal::time::{Instant, Rate};
use esp_hal::Blocking;
use esp_println::println;
use duo::Duo;
use fast::Wire;
use stackchan_core::light::{Grid, LightConfig, LightRenderer, GRID};
use stackchan_core::ring::{Mood, Ring, Tex, MAP_LEN, TEX};
use esp_hal::system::{CpuControl, Stack};
use static_cell::{ConstStaticCell, StaticCell};
use stackchan_core::{SCENE_LEN, W};

esp_bootloader_esp_idf::esp_app_desc!();

const PMIC: u8 = 0x34;
const IOX: u8 = 0x58;
const CFG: LightConfig = LightConfig { rx: 108, ry: 80, band_h: 8 };
const FPS: u64 = 62;
const FRAME_US: u64 = 1_000_000 / FPS;


fn wr(i2c: &mut I2c<'static, Blocking>, a: u8, r: u8, v: u8) -> bool {
    i2c.write(a, &[r, v]).is_ok()
}

/// 電源 IC と拡張 IO を設定する。画面の明かりは絵が出るまで消しておく。I2C が通じなければ false
fn power_up(i2c: &mut I2c<'static, Blocking>) -> bool {
    let delay = Delay::new();
    for (r, v) in [(0x97, 0x1C), (0x69, 0x35), (0x30, 0x3F), (0x90, 0x3F), (0x94, 28), (0x95, 28)] {
        if !wr(i2c, PMIC, r, v) { return false; }
    }
    delay.delay_millis(10);
    [(0x02, 0x07), (0x03, 0x8F), (0x04, 0x18), (0x05, 0x0C), (0x11, 0x10), (0x12, 0xFF), (0x13, 0xFF)]
        .into_iter().all(|(r, v)| wr(i2c, IOX, r, v))
}

/// 旧型 ILI9342C の設定。M5Stack の M5GFX（Panel_ILI9342）と同じ値
const INIT_C: [(u8, &[u8]); 13] = [
    (0xC8, &[0xFF, 0x93, 0x42]), (0xC0, &[0x12, 0x12]), (0xC1, &[0x03]), (0xC5, &[0xF2]), (0xB0, &[0xE0]), (0xF6, &[0x01, 0x00, 0x00]),
    (0xE0, &[0x00, 0x0C, 0x11, 0x04, 0x11, 0x08, 0x37, 0x89, 0x4C, 0x06, 0x0C, 0x0A, 0x2E, 0x34, 0x0F]),
    (0xE1, &[0x00, 0x0B, 0x11, 0x05, 0x13, 0x09, 0x33, 0x67, 0x48, 0x07, 0x0E, 0x0B, 0x2E, 0x33, 0x0F]),
    (0xB6, &[0x08, 0x82, 0x1D, 0x04]), (0x36, &[0x08]), (0x3A, &[0x55]), (0x21, &[]), (0x38, &[]),
];

/// 画面を初期化し、読み返して通じたかを確かめる。SPI の形は試して通じたほうを返す
fn screen_up(i2c: &mut I2c<'static, Blocking>, spi3: &mut SPI3<'static>, sck: &mut GPIO36<'static>, mosi: &mut GPIO37<'static>,
             dcp: &mut GPIO35<'static>, csp: &mut GPIO3<'static>) -> Option<Mode> {
    let delay = Delay::new();
    // 画面の部品は 2 種類ある。公式と同じくタッチ IC の版で見分ける
    let mut v = [0u8; 6];
    for _ in 0..5 {
        let _ = i2c.write(0x38u8, &[0x00, 0x00]);
        if i2c.write_read(0x38u8, &[0xA3], &mut v).is_ok() && v[0] != 0 && v[5] != 0 { break; }
        delay.delay_millis(20);
    }
    let new = v[3] == 0x12 && v[5] == 0x11;
    println!("画面 {} (版 {:02x} 製造 {:02x})", if new { "ILI9342E" } else { "ILI9342C" }, v[3], v[5]);
    let init: [(u8, &[u8]); 13] = [
        (0xDD, &[0x01]), (0x3A, &[0x55]), (0x21, &[]), (0x36, &[0x08]), (0xD5, &[0x00]), (0xB1, &[0x22]),
        (0xC8, &[0x38]), (0xCB, &[0x1C]), (0xC9, &[0x1A]), (0xCA, &[0x1A]), (0xB7, &[0x5A, 0x41, 0x11, 0x19]),
        (0xE4, &[0x04, 0x08, 0x11, 0x06, 0x12, 0x07, 0x3A, 0x76, 0x47, 0x07, 0x0F, 0x0A, 0x11, 0x19, 0x05]),
        (0xE5, &[0x02, 0x03, 0x07, 0x06, 0x12, 0x07, 0x36, 0x5F, 0x48, 0x06, 0x10, 0x0C, 0x16, 0x14, 0x09]),
    ];
    for mode in [Mode::_0, Mode::_2] {
        wr(i2c, IOX, 0x03, 0x81);
        delay.delay_millis(20);
        wr(i2c, IOX, 0x03, 0x83);
        delay.delay_millis(120);
        {
            let mut cs = Output::new(csp.reborrow(), Level::High, OutputConfig::default());
            let mut dc = Output::new(dcp.reborrow(), Level::High, OutputConfig::default());
            let mut spi = Spi::new(spi3.reborrow(), SpiConfig::default().with_frequency(Rate::from_mhz(40)).with_mode(mode)).unwrap()
                .with_sck(sck.reborrow()).with_mosi(mosi.reborrow());
            let mut cmd = |c: u8, d: &[u8]| {
                cs.set_low();
                dc.set_low();
                spi.write(&[c]).unwrap();
                embedded_hal::spi::SpiBus::flush(&mut spi).unwrap();
                dc.set_high();
                if !d.is_empty() { spi.write(d).unwrap(); embedded_hal::spi::SpiBus::flush(&mut spi).unwrap(); }
                cs.set_high();
            };
            cmd(0xDD, &[0x01]); // 新型だけが持つ命令。読み返しで型を見分ける
        }
        let d9 = peek(0xD9, sck, mosi, dcp, csp);
        println!("型の読み返し D9 = {:08x}", d9);
        wr(i2c, IOX, 0x03, 0x81);
        delay.delay_millis(20);
        wr(i2c, IOX, 0x03, 0x83);
        delay.delay_millis(120);
        {
            let mut cs = Output::new(csp.reborrow(), Level::High, OutputConfig::default());
            let mut dc = Output::new(dcp.reborrow(), Level::High, OutputConfig::default());
            let mut spi = Spi::new(spi3.reborrow(), SpiConfig::default().with_frequency(Rate::from_mhz(40)).with_mode(mode)).unwrap()
                .with_sck(sck.reborrow()).with_mosi(mosi.reborrow());
            let mut cmd = |c: u8, d: &[u8]| {
                cs.set_low();
                dc.set_low();
                spi.write(&[c]).unwrap();
                embedded_hal::spi::SpiBus::flush(&mut spi).unwrap();
                dc.set_high();
                if !d.is_empty() { spi.write(d).unwrap(); embedded_hal::spi::SpiBus::flush(&mut spi).unwrap(); }
                cs.set_high();
            };
            cmd(0x11, &[]);
            delay.delay_millis(120);
            if new { for (c, d) in init { cmd(c, d); } }
            else { for (c, d) in INIT_C { cmd(c, d); } }
            cmd(0x29, &[]);
            delay.delay_millis(50);
        }
        // 0x0A = 動作状態（起きて表示中なら 9C）、0x0C = 画素の形（16bit なら x5）
        let (st, px) = (peek(0x0A, sck, mosi, dcp, csp), peek(0x0C, sck, mosi, dcp, csp));
        println!("SPI {:?}: 状態 {:08x} 画素の形 {:08x}", mode, st, px);
        if [st >> 24, st >> 23, st >> 8, st >> 7].iter().any(|s| s & 0x94 == 0x94 && s & 0xFF != 0xFF) { return Some(mode); }
    }
    None
}

/// 先頭の 16bit。上位 = GPIO37、下位 = GPIO35 で読んだもの
fn peek(c: u8, sck: &mut GPIO36<'static>, mosi: &mut GPIO37<'static>, dcp: &mut GPIO35<'static>, csp: &mut GPIO3<'static>) -> u32 {
    let (a, b) = peek64(c, sck, mosi, dcp, csp);
    (a >> 48 << 16) as u32 | (b >> 48) as u32
}

/// 画面の中身を、線を 1 本ずつ動かして 64bit 読む。(GPIO37, GPIO35) で読んだもの
fn peek64(c: u8, sck: &mut GPIO36<'static>, mosi: &mut GPIO37<'static>, dcp: &mut GPIO35<'static>, csp: &mut GPIO3<'static>) -> (u64, u64) {
    let d = Delay::new();
    let mut cs = Output::new(csp.reborrow(), Level::High, OutputConfig::default());
    let mut ck = Output::new(sck.reborrow(), Level::Low, OutputConfig::default());
    let mut da = Flex::new(mosi.reborrow());
    da.set_low();
    da.set_output_enable(true);
    let mut dc = Flex::new(dcp.reborrow()); // 命令中は DC、読むときは画面からの出力
    dc.set_low();
    dc.set_output_enable(true);
    d.delay_micros(5);
    cs.set_low();
    d.delay_micros(1);
    for i in (0..8).rev() {
        da.set_level(if c >> i & 1 == 1 { Level::High } else { Level::Low });
        d.delay_micros(1);
        ck.set_high();
        d.delay_micros(1);
        if i == 0 {
            for x in [&mut dc, &mut da] {
                x.set_output_enable(false);
                x.apply_input_config(&InputConfig::default().with_pull(Pull::Up));
                x.set_input_enable(true);
            }
        }
        ck.set_low();
    }
    let mut v = (0u64, 0u64);
    for _ in 0..64 {
        d.delay_micros(1);
        v = (v.0 << 1 | da.is_high() as u64, v.1 << 1 | dc.is_high() as u64);
        ck.set_high();
        d.delay_micros(1);
        ck.set_low();
    }
    cs.set_high();
    v
}

const PINS: [u32; 4] = [3, 35, 36, 37];
/// 線の割り当てを控えて f を実行し、元に戻す
fn borrowed<R>(f: impl FnOnce() -> R) -> R {
    let regs = || PINS.into_iter().flat_map(|n| [0x6000_4554 + n * 4, 0x6000_9004 + n * 4, 0x6000_4074 + n * 4])
        .chain([0x6000_4004, 0x6000_4010, 0x6000_4020, 0x6000_402C]);
    let mut keep = [0u32; 16];
    for (k, a) in keep.iter_mut().zip(regs()) { *k = unsafe { (a as *const u32).read_volatile() }; }
    let r = f();
    for (k, a) in keep.iter().zip(regs()) { unsafe { (a as *mut u32).write_volatile(*k) }; }
    r
}

fn look(c: u8) -> u64 {
    borrowed(|| unsafe { peek64(c, &mut GPIO36::steal(), &mut GPIO37::steal(), &mut GPIO35::steal(), &mut GPIO3::steal()).0 })
}

/// 右上の FPS。数字は 250ms に 1 回だけ、「FPS」の字は最初に 1 回だけ送る
struct Meter { from: Instant, frames: u32, ready: bool, low: usize, high: usize, shown: u32 }

impl Meter {
    const EVERY_US: u64 = 250_000;
    const TOP: i32 = 6;
    const RIGHT: i32 = W - 8;

    /// 1 枚送り終えるたびに呼ぶ。値は、実際に送り終えた枚数を経過時間で割ったもの
    fn tick(&mut self, lcd: &mut Wire) {
        self.frames += 1;
        let us = self.from.elapsed().as_micros();
        // 1 枚の間隔の半分だけ手前から受け付け、枚数をそろえる
        if us + FRAME_US / 2 < Self::EVERY_US { return; }
        let v = ((self.frames as u64 * 10_000_000 + us / 2) / us).min(999) as usize;
        self.from = Instant::now();
        self.frames = 0;
        (self.low, self.high, self.shown) = (self.low.min(v), self.high.max(v), self.shown + 1);
        let x = Self::RIGHT - 34 - 4 * font::W as i32;
        if !self.ready {
            Self::put(lcd, Self::RIGHT - 30, &[11, 12, 13], 0x8410);
            self.ready = true;
        }
        let color = if v + 5 >= FPS as usize * 10 { 0x5F10 } else { 0xFD26 }; // 緑 / 落ちたら橙
        Self::put(lcd, x, &[v / 100, v / 10 % 10, 10, v % 10], color);
    }

    fn put(lcd: &mut Wire, x0: i32, text: &[usize], color: u16) {
        let w = text.len() * font::W;
        // 濃さ 16 段の色を先に作っておく
        let shade: [u16; 16] = core::array::from_fn(|a| {
            let f = |c: u16| (c as u32 * a as u32 / 15) as u16;
            f(color >> 11) << 11 | f(color >> 5 & 63) << 5 | f(color & 31)
        });
        let mut px = [0u16; 4 * font::W * font::H];
        for (i, &g) in text.iter().enumerate() {
            for (y, row) in font::GLYPHS[g].iter().enumerate() {
                for x in 0..font::W { px[y * w + i * font::W + x] = shade[(row >> (36 - 4 * x) & 15) as usize]; }
            }
        }
        let rect = stackchan_core::Rect { x0, y0: Self::TOP, x1: x0 + w as i32, y1: Self::TOP + font::H as i32 };
        lcd.put(rect, &px[..w * font::H]);
    }
}

#[esp_hal::main]
fn main() -> ! {
    let mut p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    Delay::new().delay_millis(1500); // USB の記録を読めるようになるまで
    println!("StackChan 揺らめく光");

    let (sda, scl) = (p.GPIO12, p.GPIO11);
    let mut i2c = I2c::new(p.I2C1, I2cConfig::default().with_frequency(Rate::from_khz(100))).unwrap()
        .with_sda(sda).with_scl(scl);

    while !power_up(&mut i2c) {
        println!("I2C が通じません（台座を付けていると起きます）");
        Delay::new().delay_millis(1000);
    }
    let _sd_cs = Output::new(p.GPIO4, Level::High, OutputConfig::default());
    screen_up(&mut i2c, &mut p.SPI3, &mut p.GPIO36, &mut p.GPIO37, &mut p.GPIO35, &mut p.GPIO3);
    // 外付けメモリの準備は 35〜37 番の線の割り当てを変えるので、画面をつなぐ前に済ませる
    let psram = Psram::new(p.PSRAM, PsramConfig::default());
    let (at, len) = psram.raw_parts();
    assert!(len >= SCENE_LEN * 4);
    let black = unsafe { core::slice::from_raw_parts_mut(at as *mut u16, SCENE_LEN) };
    black.fill(0);
    let layer = unsafe { core::slice::from_raw_parts_mut((at as *mut u16).add(SCENE_LEN), SCENE_LEN) };
    // 計算のたびに読む表は、内蔵メモリに置く
    static MAP: ConstStaticCell<[u32; MAP_LEN]> = ConstStaticCell::new([0; MAP_LEN]);
    #[repr(align(16))]
    struct Aligned(Tex);
    static TEX_AT: ConstStaticCell<Aligned> = ConstStaticCell::new(Aligned(TEX));
    static GRID_AT: ConstStaticCell<Grid> = ConstStaticCell::new(GRID);
    static DUO: StaticCell<Duo> = StaticCell::new();
    static STACK: ConstStaticCell<Stack<16384>> = ConstStaticCell::new(Stack::new());
    let mut wire = Wire::steal(fast::MHZ);
    for y in (0..240).step_by(4) { wire.put(stackchan_core::Rect::new(0, y, W, y + 4), &[0; W as usize * 4]); }
    let duo: &'static Duo = DUO.init_with(|| {
        let mut r = LightRenderer::new(CFG, layer, black, GRID_AT.take());
        r.ring = Some(Ring::new(MAP.take(), &mut TEX_AT.take().0));
        Duo::new(r, wire)
    });
    #[cfg(feature = "prof")]
    {
        // 画面が今どの行を書き換えているか（0x45）を読み続け、1 秒に何周するかを数える
        duo.wire(|w| w.wait());
        let (t, mut last, mut laps, mut top, mut n) = (Instant::now(), 0u32, 0u32, 0u32, 0u32);
        let (mut first, mut end) = (0u64, 0u64);
        for i in 0..6 { println!("行の読み出し {} {:016x}", i, look(0x45)); }
        while t.elapsed().as_micros() < 3_000_000 {
            // 先頭 8bit は空読み。続く 16bit が行の番号
            let y = (look(0x45) >> 47) as u32 & 0x3FF;
            let now = t.elapsed().as_micros();
            if y + 60 < last { laps += 1; if first == 0 { first = now; laps = 0; } end = now; }
            last = y; top = top.max(y); n += 1;
        }
        println!("画面の書き換え {} 周 / {} us = {} mHz、最後の行 {}、読み {} 回", laps, end - first, laps as u64 * 1_000_000_000 / (end - first).max(1), top, n);
        fn cc() -> u32 { let v: u32; unsafe { core::arch::asm!("rsr.ccount {0}", out(reg) v) }; v }
        let (t, c) = (Instant::now(), cc()); while t.elapsed().as_micros() < 1000 {}
        println!("1ms あたり {} サイクル", cc().wrapping_sub(c));
        static mut BUF: [u32; 1024] = [1; 1024];
        #[inline(never)] fn flash(p: &[u32]) -> u32 { let mut a = 0u32; for _ in 0..100 { for &v in p { a = a.wrapping_add(v).rotate_left(3) ^ v; } core::hint::black_box(a); } a }
        #[esp_hal::ram] #[inline(never)] fn ram(p: &[u32]) -> u32 { let mut a = 0u32; for _ in 0..100 { for &v in p { a = a.wrapping_add(v).rotate_left(3) ^ v; } core::hint::black_box(a); } a }
        let b = unsafe { &*core::ptr::addr_of!(BUF) };
        for _ in 0..2 { let c = cc(); let x = flash(b); let d = cc(); let y = ram(b); let e = cc(); println!("1 回あたり サイクルの100倍 フラッシュ {} 内蔵 {} {}", d.wrapping_sub(c) / 1024, e.wrapping_sub(d) / 1024, x ^ y); }
        // SIMD で開いた結果を、1 画素ずつの計算と突き合わせる（65,536 色すべて）
        let mut bad = 0;
        duo.wire(|w| {
            let mut a = w.try_take().unwrap(); let mut b = w.try_take().unwrap();
            for top in 0..256u32 {
                let px: [u16; 256] = core::array::from_fn(|i| (top << 8 | i as u32).rotate_left(3) as u16);
                let (mut x, mut y) = (fast::Out::new(fast::words(&mut a)), fast::Out::new(fast::words(&mut b)));
                x.gap(); x.gap(); y.gap(); y.gap();
                x.pixels(&px); y.pixels_plain(&px);
                bad += fast::words(&mut a)[..1026].iter().zip(&fast::words(&mut b)[..1026]).filter(|(a, b)| a != b).count();
            }
            w.send(a, 32); w.send(b, 32); w.wait();
        });
        println!("開く処理の食い違い {}", bad);
        let mut band = duo::Band([0; 232 * 8]);
        let mut sc = world::Scenario::new(1);
        for i in 0..12 { let f = sc.at(i * 40, true); duo.prof(&f, i as f32 * 40.0, 1.0, &mut band); }
    }
    let mut cpu = CpuControl::new(p.CPU_CTRL);
    let _other = cpu.start_app_core(STACK.take(), move || duo.help()).unwrap();
    println!("明かり {}", wr(&mut i2c, PMIC, 0x99, 26) && wr(&mut i2c, PMIC, 0x90, 0xBF));

    // (名前, 縁の場面, 声の大きさ %, 秒)。シミュレーターの --ring と同じ順
    const SCENES: [(&str, Mood, i32, u64); 8] = [
        ("待っている", Mood::Listen, 0, 4), ("小声", Mood::Listen, 45, 4), ("大声", Mood::Listen, 100, 5), ("考え中", Mood::Think, 0, 4),
        ("完了", Mood::Done, 0, 3), ("待っている", Mood::Listen, 0, 2), ("会話", Mood::Listen, 75, 5), ("取り消し", Mood::Cancel, 0, 3),
    ];
    let mut band = duo::Band([0; 232 * 8]);
    let mut meter = Meter { from: Instant::now(), frames: 0, ready: false, low: 999, high: 0, shown: 0 };
    let mut sc = world::Scenario::new(1);
    let (mut late, mut frames, mut slip) = (0u32, 0u32, 0u64);
    let (start, mut slot) = (Instant::now(), 2u64); // 最初の支度は表も作るので、2 枠あける
    loop {
        for (name, mood, loud, secs) in SCENES {
            let (mut sum, mut max, mut over, mut px, mut px_max) = (0u64, 0u64, 0u32, 0u64, 0u32);
            let n = secs * FPS;
            let began = Instant::now();
            for _ in 0..n {
                // 時刻は FPS の枠で進める
                let ms = slot * FRAME_US / 1000;
                let mut face = sc.at(ms as i32, loud > 0);
                face.mouth_weight = face.mouth_weight * loud / 100;
                duo.begin(&face, (ms % 3_600_000) as f32, face.mouth_weight as f32 / 80.0, |r| r.mood = mood);
                while start.elapsed().as_micros() < slot * FRAME_US { duo.wire(|w| w.pump()); }
                let t = Instant::now();
                slip = slip.max(start.elapsed().as_micros() - slot * FRAME_US);
                duo.draw(&mut band);
                duo.wire(|w| meter.tick(w)); // 残りの送信は次のフレームの計算と重ねる
                let us = t.elapsed().as_micros();
                sum += us; max = max.max(us); over += (us > FRAME_US) as u32;
                let p = duo.px.load(core::sync::atomic::Ordering::Relaxed);
                px += p as u64; px_max = px_max.max(p);
                let now = start.elapsed().as_micros() / FRAME_US;
                // 次の枠に少しはみ出しただけなら、続けて描いて追いつく。1 枠を超えて遅れたときだけ飛ばす
                let next = now.max(slot + 1);
                late += (next - slot - 1) as u32;
                slot = next;
                frames += 1;
            }
            let us = began.elapsed().as_micros();
            let c = n * 1_000_000 * 100 / us;
            println!("{} 平均 {} 最長 {} us 枠超え {}/{} 実測 {}.{:02} fps | 画素 {} 最大 {}",
                name, sum / n, max, over, n, c / 100, c % 100, px / n, px_max);
        }
        println!("ここまで {} 枚、落とした枠 {}、描き始めの遅れ 最大 {} us、右上の表示 最小 {}.{} 最大 {}.{}", frames, late, slip, meter.low / 10, meter.low % 10, meter.high / 10, meter.high % 10);
        (meter.low, meter.high, meter.shown, slip) = (999, 0, 0, 0);
        // 今出ている絵が画面の部品まで届いているかを、数か所だけ読み返す
        duo.wire(|w| {
            let mut at = |x: u16, y: u16| {
                let ([a, b], [c, d]) = (x.to_be_bytes(), y.to_be_bytes());
                w.cmd(0x2A, &[a, b, 1, 0x3F]);
                w.cmd(0x2B, &[c, d, 0, 0xEF]);
                (look(0x2E) >> 32) as u32 & 0xFF_FFFF
            };
            println!("読み返し 中央 {:06x} 縁の右 {:06x} 縁の下 {:06x} 左上の隅 {:06x} FPS の F {:06x}", at(160, 110), at(270, 130), at(160, 230), at(2, 2), at(284, 14));
        });
    }
}

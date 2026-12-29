//! 画面 1 枚（1920x1200）を組み立てる。窓が無くても画像に書き出せる。
use crate::device::{Device, SimSink};
use crate::draw::{Canvas, Text};
use crate::eval::{self, Params, Report, Work};
use crate::gpu::Gpu;
use crate::search::{start_params, State, SPEEDS};
use crate::world::{rgb888, Rng, Scenario, Servo};
use stackchan_core::face::Emotion;
use stackchan_core::render::{Renderer, Strategy};
use stackchan_core::{Rect, H, W};
use std::sync::{Arc, Mutex};

pub const WIN_W: i32 = 1920;
/// 1200 からメニューバーの 30 を引いた高さ
pub const WIN_H: i32 = 1170;
const ROBOT_W: i32 = 960;

const BG: u32 = 0x10131a;
const PANEL: u32 = 0x181c26;
const FG: u32 = 0xe8ecf4;
const DIM: u32 = 0x929cb0;
const GRID: u32 = 0x2b3242;
const ACCENT: u32 = 0x5cc8ff;
const GOOD: u32 = 0x6fe0a0;
const BAD: u32 = 0xff7a6b;
const WARN: u32 = 0xffc766;

pub struct App {
    dev: &'static Device,
    bg: &'static [u16],
    st: Arc<Mutex<State>>,
    gpu: Gpu,
    text: Text,
    live: Live,
    sink: SimSink<'static>,
    lcd32: Vec<u32>,
    params: Params,
    level: usize,
    scenario: Scenario,
    compare: [Report; 3],
    pub strategy: Strategy,
    pub overlay: bool,
    pub glass: bool,
    pub talking: bool,
    pub emotion: Option<usize>,
    pub auto_head: bool,
    pub cam: (f32, f32),
    pub yaw: Servo,
    pub pitch: Servo,
    rng: Rng,
    next_head: f64,
    servo_t: f64,
    next_frame: f64,
    last_ms: f64,
    windows: Vec<Rect>,
    shown: std::collections::VecDeque<f64>,
    frames: u64,
    psnr: f64,
}

/// 描画本体と、それが借りている領域の組。設定が替わるたびに丸ごと作り直す
struct Live { r: Renderer<'static>, work: *mut Work }

impl Live {
    fn new(p: &Params, bg: &'static [u16]) -> Self {
        let work = Box::into_raw(Box::new(Work::new()));
        // r は work を借り続ける。work は Drop でだけ解放し、r は外へ渡さない
        Self { r: unsafe { &mut *work }.renderer(p, bg), work }
    }
}
impl Drop for Live {
    fn drop(&mut self) { drop(unsafe { Box::from_raw(self.work) }); }
}

impl App {
    pub fn new(dev: &'static Device, bg: &'static [u16], st: Arc<Mutex<State>>) -> Result<Self, String> {
        let params = start_params();
        let mut a = Self {
            dev, bg, st, gpu: Gpu::new(ROBOT_W as u32, WIN_H as u32)?, text: Text::new()?,
            live: Live::new(&params, bg), sink: SimSink::new(dev), lcd32: vec![0; (W * H) as usize],
            params, level: 0, scenario: Scenario::new(1, SPEEDS[0]), compare: [Report::default(); 3],
            strategy: Strategy::Spans, overlay: true, glass: true, talking: true, emotion: None, auto_head: true,
            cam: (0.45, 0.16), yaw: Servo::yaw(), pitch: Servo::pitch(), rng: Rng(7), next_head: 800.0, servo_t: 0.0,
            next_frame: 0.0, last_ms: 0.0, windows: Vec::new(), shown: Default::default(), frames: 0, psnr: 0.0,
        };
        a.measure();
        Ok(a)
    }

    fn measure(&mut self) {
        let mut w = Work::new();
        for (i, s) in [Strategy::Full, Strategy::Bbox, Strategy::Spans].into_iter().enumerate() {
            let mut p = self.params;
            p.cfg.strategy = s;
            self.compare[i] = eval::run(self.dev, self.bg, &mut w, &p, 1, SPEEDS[self.level], 600);
        }
    }

    pub fn step(&mut self, now: f64) {
        let (p, level) = {
            let s = self.st.lock().unwrap();
            (s.best[s.level].map(|b| b.p), s.level)
        };
        let p = p.unwrap_or_else(start_params);
        if p != self.params || level != self.level {
            if level != self.level { self.scenario.speed = SPEEDS[level]; }
            (self.params, self.level) = (p, level);
            self.live = Live::new(&p, self.bg);
            self.measure();
        }
        self.live.r.cfg.strategy = self.strategy;

        if self.auto_head && now >= self.next_head {
            self.next_head = now + self.rng.range(1200, 3200) as f64;
            let speed = self.rng.range(150, 600) as f64;
            self.yaw.move_to(self.rng.range(-450, 450) as f64, speed);
            self.pitch.move_to(self.rng.range(60, 420) as f64, speed);
        }
        while self.servo_t < now { self.yaw.tick(); self.pitch.tick(); self.servo_t += 20.0; }

        // 実機の見積もり時間どおりの間隔でだけ画面を更新する
        for _ in 0..2 {
            if now < self.next_frame { break; }
            let e = self.emotion.map(|i| Emotion::ALL[i]);
            let (face, c) = self.scenario.at(now, e, self.talking);
            self.sink.begin();
            let s = self.live.r.frame(&face, self.glass.then_some(c), &mut self.sink);
            self.last_ms = self.sink.end(&s) / 1000.0;
            self.windows.clone_from(&self.sink.windows);
            let step = self.last_ms.max(1000.0 / self.dev.target_fps);
            self.next_frame = if now - self.next_frame > 100.0 { now + step } else { self.next_frame + step };
            self.shown.push_back(now);
            for (d, &s) in self.lcd32.iter_mut().zip(&self.sink.lcd) { *d = rgb888(s); }
            if self.glass && self.frames % 20 == 0 {
                self.psnr = self.gpu.psnr(self.live.r.scene(), &self.sink.lcd, &self.params.shape, c);
            }
            self.frames += 1;
        }
        while self.shown.front().is_some_and(|t| now - t > 1000.0) { self.shown.pop_front(); }
    }

    pub fn lcd(&self) -> &[u32] {
        &self.lcd32
    }

    pub fn compose(&mut self, px: &mut [u32]) {
        let mut c = Canvas { px, w: WIN_W, h: WIN_H };
        let (yaw, pitch) = (self.yaw.degrees(), self.pitch.degrees());
        let view = self.gpu.robot(&self.lcd32, -(yaw as f32).to_radians(), (pitch as f32).to_radians(), self.cam);
        for y in 0..WIN_H as usize {
            let (a, b) = (y * WIN_W as usize, y * ROBOT_W as usize);
            c.px[a..a + ROBOT_W as usize].copy_from_slice(&view[b..b + ROBOT_W as usize]);
            c.px[a + ROBOT_W as usize..a + WIN_W as usize].fill(BG);
        }
        let t = &mut self.text;
        t.put(&mut c, 32, 52, 24, FG, "スタックちゃん シミュレーター");
        t.put(&mut c, 32, 82, 15, DIM, &format!("首  左右 {yaw:+.1}度   上下 {pitch:.1}度"));
        t.put(&mut c, 32, 1112, 14, DIM, "1 全画面  2 矩形1つ  3 帯ごと    D 送信範囲の枠    G ガラス    E 表情    スペース 会話");
        t.put(&mut c, 32, 1140, 14, DIM, "矢印 首を動かす    R 首の自動    L ループの一時停止    ドラッグ 視点    Esc 終了");

        // ---- LCD の拡大 ----
        let (lx, ly) = (984, 72);
        t.put(&mut c, lx, 52, 17, FG, "本体の画面（2倍）");
        for y in 0..H * 2 {
            for x in 0..W * 2 {
                c.px[((ly + y) * WIN_W + lx + x) as usize] = self.lcd32[(y / 2 * W + x / 2) as usize];
            }
        }
        if self.overlay {
            for r in &self.windows { c.frame(lx + r.x0 * 2, ly + r.y0 * 2, (r.x1 - r.x0) * 2, (r.y1 - r.y0) * 2, WARN, 0.55); }
            t.right(&mut c, lx + 640, 52, 14, WARN, "黄色い枠 = このフレームで送った範囲");
        }

        // ---- 数値 ----
        let x = 1652;
        let budget = self.dev.budget_ms();
        t.put(&mut c, x, 96, 14, DIM, "画面の更新（見積もり）");
        let fps = self.shown.len();
        t.put(&mut c, x, 148, 44, if fps as f64 >= self.dev.target_fps - 2.0 { GOOD } else { BAD }, &format!("{fps} fps"));
        let sent = self.sink.sent_px as f64 / (W * H) as f64 * 100.0;
        for (i, (k, v)) in [
            ("1フレーム", format!("{:.1} ms", self.last_ms)),
            ("送信量", format!("{sent:.0} %")),
            ("窓の数", format!("{}", self.windows.len())),
            ("画質 PSNR", format!("{:.1} dB", self.psnr)),
            ("内蔵メモリ", format!("{} KB", self.params.sram_bytes() / 1024)),
        ].into_iter().enumerate() {
            let y = 186 + i as i32 * 28;
            t.put(&mut c, x, y, 15, DIM, k);
            t.right(&mut c, 1896, y, 15, FG, &v);
        }
        t.put(&mut c, x, 358, 14, DIM, "送り方の比較（平均）");
        for (i, name) in ["1 全画面", "2 矩形1つ", "3 帯ごと"].into_iter().enumerate() {
            let y = 388 + i as i32 * 54;
            let r = &self.compare[i];
            let on = [Strategy::Full, Strategy::Bbox, Strategy::Spans][i] == self.strategy;
            t.put(&mut c, x, y, 15, if on { FG } else { DIM }, name);
            t.right(&mut c, 1896, y, 15, FG, &format!("{:.1} ms", r.avg_ms));
            let full = 244.0;
            c.rect(x, y + 9, full as i32, 8, GRID, 1.0);
            c.rect(x, y + 9, (r.avg_ms / 45.0 * full).min(full) as i32, 8, if r.worst_ms <= budget { GOOD } else { BAD }, 1.0);
            c.rect(x + (1000.0 / self.dev.target_fps / 45.0 * full) as i32, y + 5, 2, 16, FG, 0.9);
        }
        t.put(&mut c, x, 546, 13, DIM, &format!("白い線 = {:.0}fps の枠", self.dev.target_fps));

        // ---- ループ ----
        let s = self.st.lock().unwrap();
        let (gx, gy, gw, gh) = (984, 620, 912, 250);
        t.put(&mut c, gx, 600, 17, FG, &format!("最適化ループ  {}世代  {}通り", s.generation, s.evals));
        t.right(&mut c, gx + gw, 600, 14, DIM, &format!("速さ×{} を探索中  {}周目", SPEEDS[s.level], s.round + 1));
        c.rect(gx, gy, gw, gh, PANEL, 1.0);
        let (x0, x1, y0, y1) = (6.0, 24.0, 0.0, 34_000.0);
        let sx = |ms: f64| gx + ((ms.clamp(x0, x1) - x0) / (x1 - x0) * gw as f64) as i32;
        let sy = |p: f64| gy + gh - ((p.clamp(y0, y1) - y0) / (y1 - y0) * gh as f64) as i32;
        for ms in [8.0, 12.0, 16.0, 20.0] {
            c.rect(sx(ms), gy, 1, gh, GRID, 1.0);
            t.put(&mut c, sx(ms) + 5, gy + gh - 8, 12, DIM, &format!("{ms:.0}ms"));
        }
        for p in [10_000.0, 20_000.0, 30_000.0] {
            c.rect(gx, sy(p), gw, 1, GRID, 1.0);
            t.put(&mut c, gx + 6, sy(p) - 5, 12, DIM, &format!("{p:.0}画素"));
        }
        c.rect(sx(budget), gy, 2, gh, WARN, 0.9);
        t.put(&mut c, sx(budget) + 8, gy + gh - 40, 13, WARN, &format!("上限 {budget:.1}ms"));
        for p in &s.points {
            let (a, b) = (sx(p.worst_ms), sy(p.px as f64));
            c.dot(a.clamp(gx + 3, gx + gw - 4), b.clamp(gy + 3, gy + gh - 4), 2, if p.ok { ACCENT } else { BAD }, 0.45);
        }
        if let Some(b) = s.best[s.level] {
            let (a, y) = (sx(b.r.worst_ms), sy(b.p.glass_px() as f64));
            c.dot(a, y, 7, FG, 1.0); c.dot(a, y, 5, GOOD, 1.0);
        }
        t.put(&mut c, gx, gy + gh + 22, 13, DIM, "横: 最長の1フレーム  縦: ガラスの大きさ  1点 = 1通り  緑 = いまの最良（8通りの動きで確認）");

        // ---- 結果 ----
        let y = 934;
        let cols = [984, 1084, 1230, 1370, 1470, 1590, 1720];
        for (cx, h) in cols.iter().zip(["動き", "ガラス", "外/内半径", "帯", "すき間", "最長", "CPU / SPI"]) { t.put(&mut c, *cx, y, 13, DIM, h); }
        for (i, b) in s.best.iter().enumerate() {
            let y = y + 28 + i as i32 * 27;
            let col = if i == s.level { FG } else { DIM };
            if i == s.level { c.rect(976, y - 19, 920, 26, GRID, 0.7); }
            t.put(&mut c, cols[0], y, 15, col, &format!("×{}", SPEEDS[i]));
            let Some(b) = b else { t.put(&mut c, cols[1], y, 15, DIM, "まだ"); continue };
            for (k, v) in [format!("{}画素", b.p.glass_px()), format!("{} / {}", b.p.shape.r_out, b.p.shape.r_in), format!("{}行", b.p.cfg.band_h),
                format!("{}", b.p.cfg.merge_gap), format!("{:.2}ms", b.r.worst_ms), format!("{:.0}% / {:.0}%", b.r.cpu_pct, b.r.spi_pct)].iter().enumerate() {
                t.put(&mut c, cols[k + 1], y, 15, col, v);
            }
        }
        for (i, l) in s.log.iter().rev().take(4).enumerate() {
            t.put(&mut c, 984, 1070 + i as i32 * 23, 13, if i == 0 { ACCENT } else { DIM }, l);
        }
        t.put(&mut c, 984, 1160, 12, DIM, "時間は device.conf の値からの見積もり");
    }
}

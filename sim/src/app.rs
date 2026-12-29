//! 画面 1 枚（1920x1200）を組み立てる。窓が無くても画像に書き出せる。
use crate::device::{Device, SimSink};
use crate::draw::{Canvas, Text};
use crate::eval::{self, Params, Report, Work};
use crate::gpu::Gpu;
use crate::search::{start_params, State, NAMES, VOICES};
use crate::world::{rgb888, Rng, Scenario, Servo};
use stackchan_core::face::Emotion;
use stackchan_core::light::LightRenderer;
use stackchan_core::ring::Mood;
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
    st: Arc<Mutex<State>>,
    gpu: Gpu,
    text: Text,
    live: Live,
    sink: SimSink<'static>,
    lcd32: Vec<u32>,
    params: Params,
    level: usize,
    scenario: Scenario,
    now: Report,
    /// 円の縁を付ける。付けている間、学習の結果は使わず大きさを固定する
    pub ring: bool,
    /// None なら場面を順に回す
    pub mood: Option<Mood>,
    ring_on: bool,
    scene: (Mood, f64, &'static str),
    pub overlay: bool,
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
    /// 起動してからの最長の 1 枚と、枠を超えた枚数
    worst_ms: f64,
    over: u64,
    last_ms: f64,
    windows: Vec<Rect>,
    shown: std::collections::VecDeque<f64>,
    frames: u64,
}

/// 描画本体と、それが借りている領域の組。設定が替わるたびに丸ごと作り直す
struct Live { r: LightRenderer<'static>, work: *mut Work }

impl Live {
    fn new(p: &Params, ring: bool) -> Self {
        let work = Box::into_raw(Box::new(Work::new()));
        // r は work を借り続ける。work は Drop でだけ解放し、r は外へ渡さない
        let w = unsafe { &mut *work };
        Self { r: if ring { w.ringed(p) } else { w.renderer(p) }, work }
    }
}
impl Drop for Live {
    fn drop(&mut self) { drop(unsafe { Box::from_raw(self.work) }); }
}

impl App {
    pub fn new(dev: &'static Device, st: Arc<Mutex<State>>) -> Result<Self, String> {
        let params = start_params();
        let mut a = Self {
            dev, st, gpu: Gpu::new(ROBOT_W as u32, WIN_H as u32)?, text: Text::new()?,
            live: Live::new(&params, false), sink: SimSink::new(dev), lcd32: vec![0; (W * H) as usize],
            params, level: 0, scenario: Scenario::new(1), now: Report::default(),
            ring: false, mood: None, ring_on: false, scene: (Mood::Listen, 0.0, ""), overlay: false, talking: true, emotion: None, auto_head: true,
            cam: (0.45, 0.16), yaw: Servo::yaw(), pitch: Servo::pitch(), rng: Rng(7), next_head: 800.0, servo_t: 0.0,
            next_frame: 0.0, worst_ms: 0.0, over: 0, last_ms: 0.0, windows: Vec::new(), shown: Default::default(), frames: 0,
        };
        a.measure();
        Ok(a)
    }

    fn measure(&mut self) {
        let f = if self.ring { eval::run_ring } else { eval::run };
        self.now = f(self.dev, &mut Work::new(), &self.params, 1, VOICES[self.level], 600);
    }

    pub fn step(&mut self, now: f64) {
        let (p, level) = {
            let s = self.st.lock().unwrap();
            (s.best[s.level].map(|b| b.p), s.level)
        };
        let (p, level) = if self.ring { (Params { rx: 108, ry: 80, band_h: 8 }, self.level) } else { (p.unwrap_or_else(start_params), level) };
        self.scene = self.pick_scene(now);
        if p != self.params || level != self.level || self.ring != self.ring_on {
            self.ring_on = self.ring;
            (self.worst_ms, self.over, self.frames) = (0.0, 0, 0);
            (self.params, self.level) = (p, level);
            self.live = Live::new(&p, self.ring);
            self.measure();
        }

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
            let (face, v) = self.scenario.at(now, e, if self.ring { self.scene.1 } else if self.talking { VOICES[self.level] } else { 0.0 });
            self.live.r.mood = self.scene.0;
            self.sink.begin();
            let s = self.live.r.frame(&face, now as f32, v, &mut self.sink);
            self.last_ms = self.sink.end(&s) / 1000.0;
            if self.frames > 0 {
                self.worst_ms = self.worst_ms.max(self.last_ms);
                self.over += (self.last_ms > 1000.0 / self.dev.target_fps) as u64;
            }
            self.windows.clone_from(&self.sink.windows);
            let step = self.last_ms.max(1000.0 / self.dev.target_fps);
            self.next_frame = if now - self.next_frame > 100.0 { now + step } else { self.next_frame + step };
            self.shown.push_back(now);
            for (d, &s) in self.lcd32.iter_mut().zip(&self.sink.lcd) { *d = rgb888(s); }
            self.frames += 1;
        }
        while self.shown.front().is_some_and(|t| now - t > 1000.0) { self.shown.pop_front(); }
    }

    /// 円の縁の場面と声の大きさ。元の動画と同じ順に、聞く、考える、終わり、聞く、取り消し
    fn pick_scene(&self, now: f64) -> (Mood, f64, &'static str) {
        let talk = |v: f64| if self.talking { v } else { 0.0 };
        if let Some(m) = self.mood {
            return match m { Mood::Listen => (m, talk(0.9), "聞いている"), Mood::Think => (m, 0.0, "考え中"), Mood::Done => (m, 0.0, "完了"), Mood::Cancel => (m, 0.0, "取り消し") };
        }
        match now / 1000.0 % 30.0 {
            s if s < 3.0 => (Mood::Listen, 0.0, "待っている"),
            s if s < 7.0 => (Mood::Listen, talk(0.45), "聞いている（小声）"),
            s if s < 13.0 => (Mood::Listen, talk(1.0), "聞いている（大声）"),
            s if s < 16.5 => (Mood::Think, 0.0, "考え中"),
            s if s < 19.0 => (Mood::Done, 0.0, "完了"),
            s if s < 21.0 => (Mood::Listen, 0.0, "待っている"),
            s if s < 26.5 => (Mood::Listen, talk(0.8), "聞いている（会話）"),
            _ => (Mood::Cancel, 0.0, "取り消し"),
        }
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
        t.put(&mut c, 32, 1112, 14, DIM, "D 送信範囲の枠    E 表情    スペース 会話の入り切り    C 円の縁    M 縁の場面");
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
        let fps = match (self.shown.front(), self.shown.back()) { (Some(a), Some(b)) if b > a => (self.shown.len() - 1) as f64 * 1000.0 / (b - a), _ => 0.0 };
        t.put(&mut c, x, 148, 44, if fps >= self.dev.target_fps - 0.5 { GOOD } else { BAD }, &format!("{fps:.1} fps"));
        let sent = self.sink.sent_px as f64 / (W * H) as f64 * 100.0;
        for (i, (k, v)) in [
            ("1フレーム", format!("{:.1} ms", self.last_ms)),
            ("最長", format!("{:.1} ms、超過 {}枚", self.worst_ms, self.over)),
            ("送信量", format!("{sent:.0} %")),
            ("窓の数", format!("{}", self.windows.len())),
            if self.ring { ("場面", self.scene.2.to_string()) } else { ("声", NAMES[self.level].to_string()) },
            ("光の格子", format!("{}", self.sink.cells)),
        ].into_iter().enumerate() {
            let y = 186 + i as i32 * 28;
            t.put(&mut c, x, y, 15, DIM, k);
            t.right(&mut c, 1896, y, 15, FG, &v);
        }
        t.put(&mut c, x, 358, 14, DIM, if self.ring { "内訳（平均、2 CPU で分担）" } else { "1フレームの内訳（平均）" });
        let r = &self.now;
        let (cells, px) = (r.cells * self.dev.cyc_light_cell, (if self.ring { self.params.px() as f64 } else { r.coverage_pct / 100.0 * (W * H) as f64 }) * self.dev.cyc_light_px);
        let sent = r.coverage_pct / 100.0 * (W * H) as f64;
        // 円の縁つきは 2 つの CPU で分け、速い回路で送る
        let (cpus, spi) = if self.ring { (2.0, sent * 16.0 / self.dev.fast_mhz / 1000.0) } else { (1.0, self.dev.spi_us(sent) / 1000.0) };
        for (i, (name, ms)) in [(if self.ring { "光と円の縁の計算" } else { "光の計算" }, (cells / self.dev.cpu_mhz / 1000.0 + r.ring_ms) / cpus), ("色の補間", px / self.dev.cpu_mhz / 1000.0 / cpus), ("画面へ送信", spi)].into_iter().enumerate() {
            let y = 388 + i as i32 * 54;
            t.put(&mut c, x, y, 15, FG, name);
            t.right(&mut c, 1896, y, 15, FG, &format!("{ms:.1} ms"));
            let full = 244.0;
            c.rect(x, y + 9, full as i32, 8, GRID, 1.0);
            c.rect(x, y + 9, (ms / 20.0 * full).min(full) as i32, 8, if i == 2 { ACCENT } else { GOOD }, 1.0);
            c.rect(x + (1000.0 / self.dev.target_fps / 20.0 * full) as i32, y + 5, 2, 16, FG, 0.9);
        }
        t.put(&mut c, x, 546, 13, DIM, &format!("白い線 = {:.0}fps の枠", self.dev.target_fps));

        // ---- ループ ----
        let s = self.st.lock().unwrap();
        let (gx, gy, gw, gh) = (984, 620, 912, 250);
        t.put(&mut c, gx, 600, 17, FG, &format!("最適化ループ  {}世代  {}通り", s.generation, s.evals));
        t.right(&mut c, gx + gw, 600, 14, DIM, &if self.ring { "円の縁の試作中は止めています".to_string() } else { format!("「{}」を探索中  {}周目", NAMES[s.level], s.round + 1) });
        c.rect(gx, gy, gw, gh, PANEL, 1.0);
        let (x0, x1, y0, y1) = (6.0, 24.0, 0.0, 42_000.0);
        let sx = |ms: f64| gx + ((ms.clamp(x0, x1) - x0) / (x1 - x0) * gw as f64) as i32;
        let sy = |p: f64| gy + gh - ((p.clamp(y0, y1) - y0) / (y1 - y0) * gh as f64) as i32;
        for ms in [8.0, 12.0, 16.0, 20.0] {
            c.rect(sx(ms), gy, 1, gh, GRID, 1.0);
            t.put(&mut c, sx(ms) + 5, gy + gh - 8, 12, DIM, &format!("{ms:.0}ms"));
        }
        for p in [10_000.0, 20_000.0, 30_000.0, 40_000.0] {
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
            let (a, y) = (sx(b.r.worst_ms), sy(b.p.px() as f64));
            c.dot(a, y, 7, FG, 1.0); c.dot(a, y, 5, GOOD, 1.0);
        }
        t.put(&mut c, gx, gy + gh + 22, 13, DIM, "横: 最長の1フレーム  縦: 光の大きさ  1点 = 1通り  緑 = いまの最良（8通りの動きで確認）");

        // ---- 結果 ----
        let y = 934;
        let cols = [984, 1084, 1230, 1370, 1470, 1590, 1720];
        for (cx, h) in cols.iter().zip(["声", "光", "横/縦の半径", "帯", "平均", "最長", "CPU / SPI"]) { t.put(&mut c, *cx, y, 13, DIM, h); }
        for (i, b) in s.best.iter().enumerate() {
            let y = y + 28 + i as i32 * 27;
            let col = if i == s.level { FG } else { DIM };
            if i == s.level { c.rect(976, y - 19, 920, 26, GRID, 0.7); }
            t.put(&mut c, cols[0], y, 15, col, NAMES[i]);
            let Some(b) = b else { t.put(&mut c, cols[1], y, 15, DIM, "まだ"); continue };
            for (k, v) in [format!("{}画素", b.p.px()), format!("{} / {}", b.p.rx, b.p.ry), format!("{}行", b.p.band_h),
                format!("{:.2}ms", b.r.avg_ms), format!("{:.2}ms", b.r.worst_ms), format!("{:.0}% / {:.0}%", b.r.cpu_pct, b.r.spi_pct)].iter().enumerate() {
                t.put(&mut c, cols[k + 1], y, 15, col, v);
            }
        }
        for (i, l) in s.log.iter().rev().take(4).enumerate() {
            t.put(&mut c, 984, 1070 + i as i32 * 23, 13, if i == 0 { ACCENT } else { DIM }, l);
        }
        t.put(&mut c, 984, 1160, 12, DIM, "時間は device.conf の値からの見積もり");
    }
}

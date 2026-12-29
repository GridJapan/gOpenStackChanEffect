//! 1 つの設定を、決まった動きで走らせて測る。
use crate::device::{Device, SimSink};
use crate::world::Scenario;
use stackchan_core::light::{LightConfig, LightRenderer};
use stackchan_core::light::{Grid, GRID};
use stackchan_core::ring::{Ring, Tex, MAP_LEN, TEX};
use stackchan_core::{H, SCENE_LEN, W};

pub type Params = LightConfig;

/// 描画に使う領域一式
pub struct Work { layer: Vec<u16>, black: Vec<u16>, map: Vec<u32>, tex: Box<Tex>, grid: Box<Grid> }

impl Work {
    pub fn new() -> Self {
        Self { layer: vec![0; SCENE_LEN], black: vec![0; SCENE_LEN], map: vec![0; MAP_LEN], tex: Box::new(TEX), grid: Box::new(GRID) }
    }
    pub fn renderer(&mut self, p: &Params) -> LightRenderer<'_> {
        LightRenderer::new(*p, &mut self.layer, &self.black, &mut self.grid)
    }
    /// 円の縁つき
    pub fn ringed(&mut self, p: &Params) -> LightRenderer<'_> {
        let mut r = LightRenderer::new(*p, &mut self.layer, &self.black, &mut self.grid);
        r.ring = Some(Ring::new(&mut self.map, &mut self.tex));
        r
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    pub avg_ms: f64,
    pub worst_ms: f64,
    pub cpu_pct: f64,
    pub spi_pct: f64,
    pub coverage_pct: f64,
    /// 1 フレームに計算した光の格子（平均）
    pub cells: f64,
    /// 円の縁の計算（ms、平均）
    pub ring_ms: f64,
    /// 縁の絵の点の数（平均）
    pub texels: f64,
}

pub fn run(dev: &Device, work: &mut Work, p: &Params, seed: u64, voice: f64, frames: usize) -> Report {
    run_with(dev, work.renderer(p), seed, voice, frames)
}

/// 円の縁つきで測る
pub fn run_ring(dev: &Device, work: &mut Work, p: &Params, seed: u64, voice: f64, frames: usize) -> Report {
    run_with(dev, work.ringed(p), seed, voice, frames)
}

fn run_with(dev: &Device, mut r: LightRenderer, seed: u64, voice: f64, frames: usize) -> Report {
    let mut sink = SimSink::new(dev);
    let mut sc = Scenario::new(seed);
    let mut out = Report::default();
    let period = 1e6 / dev.target_fps;
    for f in 0..=frames {
        let ms = f as f64 * period / 1000.0;
        let (face, v) = sc.at(ms, None, voice);
        sink.begin();
        let s = r.frame(&face, (seed * 10_000) as f32 + ms as f32, v, &mut sink);
        let ms = sink.end(&s) / 1000.0;
        if f == 0 { continue; } // 起動直後の全画面は数えない
        out.avg_ms += ms;
        out.worst_ms = out.worst_ms.max(ms);
        out.cpu_pct += sink.cpu_busy / period * 100.0;
        out.spi_pct += sink.spi_busy / period * 100.0;
        out.coverage_pct += sink.sent_px as f64 / (W * H) as f64 * 100.0;
        out.cells += sink.cells as f64;
        out.ring_ms += sink.ring_us / 1000.0;
        out.texels += sink.texels as f64;
    }
    let n = frames as f64;
    for v in [&mut out.avg_ms, &mut out.cpu_pct, &mut out.spi_pct, &mut out.coverage_pct, &mut out.cells, &mut out.ring_ms, &mut out.texels] { *v /= n; }
    out
}

//! 1 つの設定を、決まった動きで走らせて測る。
use crate::device::{Device, SimSink};
use crate::world::Scenario;
use stackchan_core::glass::{self, Cell, GlassShape, Row, MAX_ROWS};
use stackchan_core::render::{Config, Renderer};
use stackchan_core::{H, SCENE_LEN, W};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Params {
    pub shape: GlassShape,
    pub cfg: Config,
}

impl Params {
    /// 内蔵メモリに置く表と帯バッファの大きさ
    pub fn sram_bytes(&self) -> usize {
        glass::cell_count(&self.shape) * size_of::<Cell>()
            + (self.shape.r_out as usize * 2 + 1) * size_of::<Row>()
            + 2 * (self.cfg.band_h * W) as usize * 2
    }
    pub fn glass_px(&self) -> usize {
        glass::cell_count(&self.shape)
    }
}

/// 描画に使う領域一式
pub struct Work {
    rows: Vec<Row>,
    cells: Vec<Cell>,
    scene: Vec<u16>,
}

impl Work {
    pub fn new() -> Self {
        Self { rows: vec![Row::default(); MAX_ROWS], cells: vec![0; 60_000], scene: vec![0; SCENE_LEN] }
    }
    pub fn renderer<'a>(&'a mut self, p: &Params, bg: &'a [u16]) -> Renderer<'a> {
        Renderer::new(p.cfg, glass::build(p.shape, &mut self.rows, &mut self.cells), &mut self.scene, bg)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    pub avg_ms: f64,
    pub worst_ms: f64,
    pub cpu_pct: f64,
    pub spi_pct: f64,
    pub coverage_pct: f64,
    pub windows: f64,
}

pub fn run(dev: &Device, bg: &[u16], work: &mut Work, p: &Params, seed: u64, speed: f64, frames: usize) -> Report {
    let mut r = work.renderer(p, bg);
    let mut sink = SimSink::new(dev);
    let mut sc = Scenario::new(seed, speed);
    let mut out = Report::default();
    let period = 1e6 / dev.target_fps;
    for f in 0..=frames {
        let (face, c) = sc.at(f as f64 * period / 1000.0, None, true);
        sink.begin();
        let s = r.frame(&face, Some(c), &mut sink);
        let ms = sink.end(&s) / 1000.0;
        if f == 0 { continue; } // 起動直後の全画面は数えない
        out.avg_ms += ms;
        out.worst_ms = out.worst_ms.max(ms);
        out.cpu_pct += sink.cpu_busy / period * 100.0;
        out.spi_pct += sink.spi_busy / period * 100.0;
        out.coverage_pct += sink.sent_px as f64 / (W * H) as f64 * 100.0;
        out.windows += sink.windows.len() as f64;
    }
    let n = frames as f64;
    for v in [&mut out.avg_ms, &mut out.cpu_pct, &mut out.spi_pct, &mut out.coverage_pct, &mut out.windows] { *v /= n; }
    out
}

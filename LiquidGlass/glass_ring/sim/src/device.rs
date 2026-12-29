//! 実機の時間の見積もり。描画本体が送った窓の内訳から、CPU と SPI の時間を積み上げる。
use stackchan_core::face::FaceCost;
use stackchan_core::render::{Sink, Window};
use stackchan_core::{Rect, H, W};

#[derive(Clone, Debug)]
pub struct Device {
    pub cpu_mhz: f64,
    pub spi_mhz: f64,
    pub window_overhead_us: f64,
    pub psram_mb_s: f64,
    pub psram_scatter: f64,
    pub cyc_copy: f64,
    pub cyc_glass: f64,
    pub cyc_face_flat: f64,
    pub cyc_face_edge: f64,
    pub frame_fixed_us: f64,
    pub target_fps: f64,
    pub headroom: f64,
    pub sram_budget_kb: f64,
}

impl Device {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut m = std::collections::HashMap::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() { continue; }
            let (k, v) = line.split_once('=').ok_or(format!("読めない行: {line}"))?;
            m.insert(k.trim().to_string(), v.trim().parse::<f64>().map_err(|e| format!("{line}: {e}"))?);
        }
        let mut g = |k: &str| m.remove(k).ok_or(format!("{k} がありません"));
        let d = Self {
            cpu_mhz: g("cpu_mhz")?, spi_mhz: g("spi_mhz")?, window_overhead_us: g("window_overhead_us")?,
            psram_mb_s: g("psram_mb_s")?, psram_scatter: g("psram_scatter")?, cyc_copy: g("cyc_copy")?,
            cyc_glass: g("cyc_glass")?, cyc_face_flat: g("cyc_face_flat")?, cyc_face_edge: g("cyc_face_edge")?, frame_fixed_us: g("frame_fixed_us")?,
            target_fps: g("target_fps")?, headroom: g("headroom")?, sram_budget_kb: g("sram_budget_kb")?,
        };
        if let Some(k) = m.keys().next() { return Err(format!("知らない項目: {k}")); }
        Ok(d)
    }
    pub fn budget_ms(&self) -> f64 {
        1000.0 / self.target_fps * self.headroom
    }
    pub fn spi_us(&self, px: f64) -> f64 {
        px * 16.0 / self.spi_mhz
    }
    fn render_us(&self, w: &Window) -> f64 {
        let read = 2.0 / self.psram_mb_s; // 1 画素を PSRAM から読む時間(us)
        let (c, g) = (w.copy_px as f64, w.glass_px as f64);
        c * (read + self.cyc_copy / self.cpu_mhz) + g * (read * self.psram_scatter + self.cyc_glass / self.cpu_mhz)
    }
    /// 顔の描き直し。背景に戻すときは PSRAM の読みと書きで 2 回ぶん
    pub fn face_us(&self, c: &FaceCost) -> f64 {
        c.restore as f64 * (4.0 / self.psram_mb_s + self.cyc_copy / self.cpu_mhz)
            + (c.flat as f64 * self.cyc_face_flat + c.edge as f64 * self.cyc_face_edge) / self.cpu_mhz
    }
}

/// 帯バッファ 2 本で「次を描きながら前を送る」動きをまねる。
/// esp_lcd は次の窓の命令を出す前に前の転送の終わりを待つので、そこで CPU も止まる。
pub struct SimSink<'d> {
    dev: &'d Device,
    pub lcd: Vec<u16>,
    buf: [Vec<u16>; 2],
    cur: usize,
    cpu_t: f64,
    spi_t: f64,
    pub cpu_busy: f64,
    pub spi_busy: f64,
    pub sent_px: u32,
    pub windows: Vec<Rect>,
}

impl<'d> SimSink<'d> {
    pub fn new(dev: &'d Device) -> Self {
        let n = (W * H) as usize;
        Self { dev, lcd: vec![0; n], buf: [vec![0; n], vec![0; n]], cur: 0, cpu_t: 0.0, spi_t: 0.0,
               cpu_busy: 0.0, spi_busy: 0.0, sent_px: 0, windows: Vec::new() }
    }
    pub fn begin(&mut self) {
        self.cpu_t = 0.0; self.spi_t = 0.0; self.cpu_busy = 0.0; self.spi_busy = 0.0;
        self.sent_px = 0; self.windows.clear();
    }
    /// 1 フレームの時間(us)。顔の描き直しと固定の手間は先頭に CPU だけで行う
    pub fn end(&mut self, face: &FaceCost) -> f64 {
        let head = self.dev.frame_fixed_us + self.dev.face_us(face);
        self.cpu_busy += head;
        head + self.cpu_t.max(self.spi_t)
    }
}

impl Sink for SimSink<'_> {
    fn buffer(&mut self) -> &mut [u16] {
        &mut self.buf[self.cur]
    }
    fn flush(&mut self, w: &Window) {
        let r = w.rect;
        let n = (r.x1 - r.x0) as usize;
        for y in r.y0..r.y1 {
            let d = (y * W + r.x0) as usize;
            let s = (y - r.y0) as usize * n;
            self.lcd[d..d + n].copy_from_slice(&self.buf[self.cur][s..s + n]);
        }
        let render = self.dev.render_us(w);
        let send = self.dev.spi_us(r.area() as f64);
        self.cpu_t = (self.cpu_t + render).max(self.spi_t) + self.dev.window_overhead_us;
        self.spi_t = self.cpu_t + send;
        self.cpu_busy += render + self.dev.window_overhead_us;
        self.spi_busy += send;
        self.sent_px += r.area() as u32;
        self.windows.push(r);
        self.cur ^= 1;
    }
}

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
    pub cyc_copy: f64,
    pub cyc_light_px: f64,
    pub cyc_light_cell: f64,
    pub cyc_ring_px: f64,
    pub cyc_ring_texel: f64,
    pub cyc_spread_px: f64,
    pub shape_us: f64,
    pub fast_mhz: f64,
    pub fast_lead_us: f64,
    pub fast_texel_us: f64,
    pub cyc_face_flat: f64,
    pub cyc_face_edge: f64,
    pub frame_fixed_us: f64,
    pub target_fps: f64,
    pub headroom: f64,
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
            psram_mb_s: g("psram_mb_s")?, cyc_copy: g("cyc_copy")?,
            cyc_light_px: g("cyc_light_px")?, cyc_light_cell: g("cyc_light_cell")?,
            cyc_ring_px: g("cyc_ring_px")?, cyc_ring_texel: g("cyc_ring_texel")?, cyc_spread_px: g("cyc_spread_px")?,
            shape_us: g("shape_us")?, fast_mhz: g("fast_mhz")?, fast_lead_us: g("fast_lead_us")?, fast_texel_us: g("fast_texel_us")?, cyc_face_flat: g("cyc_face_flat")?, cyc_face_edge: g("cyc_face_edge")?, frame_fixed_us: g("frame_fixed_us")?,
            target_fps: g("target_fps")?, headroom: g("headroom")?,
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
        (w.light_px as f64 * self.cyc_light_px + w.cells as f64 * self.cyc_light_cell) / self.cpu_mhz + self.ring_us(w)
    }
    fn ring_us(&self, w: &Window) -> f64 {
        (w.ring_px as f64 * self.cyc_ring_px + w.ring_texels as f64 * self.cyc_ring_texel) / self.cpu_mhz
    }
    /// 顔の描き直し。背景に戻すときは PSRAM の読みと書きで 2 回ぶん
    pub fn face_us(&self, c: &FaceCost) -> f64 {
        c.restore as f64 * (4.0 / self.psram_mb_s + self.cyc_copy / self.cpu_mhz)
            + (c.flat as f64 * self.cyc_face_flat + c.edge as f64 * self.cyc_face_edge) / self.cpu_mhz
    }
}

/// 円の縁つきは、本体と同じく 2 つの CPU で描き、黒い所を飛ばして速い回路で送る形として数える（device/src/duo.rs）。
/// 縁なしは、帯バッファ 2 本で「次を描きながら前を送る」動きをまねる。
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
    /// 円の縁つきで、前のフレームに光っていた 8x4 画素の升
    lit: Vec<bool>,
    fast: bool,
    pub texels: u32,
    pub sent_px: u32,
    pub cells: u32,
    pub ring_us: f64,
    pub windows: Vec<Rect>,
}

impl<'d> SimSink<'d> {
    pub fn new(dev: &'d Device) -> Self {
        let n = (W * H) as usize;
        Self { dev, lcd: vec![0; n], buf: [vec![0; n], vec![0; n]], cur: 0, cpu_t: 0.0, spi_t: 0.0,
               cpu_busy: 0.0, spi_busy: 0.0, lit: vec![true; (W / 8 * (H / 4)) as usize], fast: false, texels: 0, sent_px: 0, cells: 0, ring_us: 0.0, windows: Vec::new() }
    }
    pub fn begin(&mut self) {
        self.cpu_t = 0.0; self.spi_t = 0.0; self.cpu_busy = 0.0; self.spi_busy = 0.0;
        self.sent_px = 0; self.cells = 0; self.texels = 0; self.fast = false; self.ring_us = 0.0; self.windows.clear();
    }
    /// 1 フレームの時間(us)。顔の描き直しと固定の手間は先頭に CPU だけで行う
    pub fn end(&mut self, face: &FaceCost) -> f64 {
        if self.fast {
            // 顔の描き直しは前のフレームの空き時間に済ませる
            self.cpu_busy = (self.cpu_busy + self.dev.shape_us + self.dev.face_us(face)) / 2.0;
            self.ring_us += self.dev.shape_us;
            return self.dev.fast_lead_us + self.spi_busy + self.texels as f64 * self.dev.fast_texel_us;
        }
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
        self.cells += w.cells;
        self.ring_us += self.dev.ring_us(w);
        let render = self.dev.render_us(w);
        if w.ring_px > 0 {
            self.fast = true;
            self.texels += w.ring_texels;
            let mut sent = 0;
            for y in (r.y0..r.y1).step_by(4) {
                let mut from = None;
                for x in (r.x0..r.x1 + 8).step_by(8) {
                    let end = (y + 4).min(r.y1);
                    let send = x < r.x1 && {
                        let now = (y..end).any(|y| (x..(x + 8).min(r.x1)).any(|x| self.lcd[(y * W + x) as usize] != 0));
                        core::mem::replace(&mut self.lit[(y / 4 * (W / 8) + x / 8) as usize], now) | now
                    };
                    match (from, send) {
                        (None, true) => from = Some(x),
                        (Some(a), false) => {
                            let s = Rect::new(a, y, x.min(r.x1), end);
                            sent += s.area();
                            self.windows.push(s);
                            from = None;
                        }
                        _ => {}
                    }
                }
            }
            self.sent_px += sent as u32;
            self.spi_busy += sent as f64 * 16.0 / self.dev.fast_mhz;
            self.cpu_busy += render + sent as f64 * self.dev.cyc_spread_px / self.dev.cpu_mhz;
            self.cur ^= 1;
            return;
        }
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

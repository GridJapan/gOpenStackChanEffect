//! 光の見た目を確かめる静止画（PPM）。時刻を変えた 12 枚を並べる
use stackchan_core::{face::*, light::*, render::*, *};
use std::io::Write;
struct S { lcd: Vec<u16>, buf: Vec<u16> }
impl Sink for S {
    fn buffer(&mut self) -> &mut [u16] { &mut self.buf }
    fn flush(&mut self, w: &Window) {
        let r = w.rect; let n = (r.x1 - r.x0) as usize;
        for y in r.y0..r.y1 { let d = (y * W + r.x0) as usize; let s = (y - r.y0) as usize * n; self.lcd[d..d + n].copy_from_slice(&self.buf[s..s + n]); }
    }
}
fn main() {
    let (mut layer, black) = (vec![0; SCENE_LEN], vec![0; SCENE_LEN]);
    let cfg = LightConfig { rx: 120, ry: 84, band_h: 8 };
    let mut r = LightRenderer::new(cfg, &mut layer, &black, Box::leak(Box::new(GRID)));
    let mut s = S { lcd: vec![0; (W * H) as usize], buf: vec![0; (W * H) as usize] };
    let (nx, ny) = (4, 3);
    let mut out = vec![0u8; (nx * ny * W * H * 3) as usize];
    for i in 0..nx * ny {
        let talk = i >= 6;
        let f = Face { emotion: Emotion::ALL[(i % 6) as usize], eye_weight: Emotion::ALL[(i % 6) as usize].eye().0, mouth_weight: if talk { 55 } else { 0 }, offset_y: 0 };
        for k in 0..90 { r.frame(&f, (i * 1500 + k * 16) as f32, if talk { 0.8 } else { 0.0 }, &mut s); }
        for y in 0..H { for x in 0..W {
            let c = s.lcd[(y * W + x) as usize];
            let o = (((i / nx * H + y) * nx * W + i % nx * W + x) * 3) as usize;
            let (a, b, d) = ((c >> 11) as u32, (c >> 5 & 63) as u32, (c & 31) as u32);
            out[o] = (a * 255 / 31) as u8; out[o + 1] = (b * 255 / 63) as u8; out[o + 2] = (d * 255 / 31) as u8;
        } }
    }
    let mut f = std::fs::File::create(std::env::args().nth(1).unwrap()).unwrap();
    write!(f, "P6 {} {} 255\n", nx * W, ny * H).unwrap(); f.write_all(&out).unwrap();
    println!("送る画素 {}", cfg.px());
}

//! 円の縁の見た目を確かめる静止画（PPM）。声の大きさと場面を変えて並べる
use stackchan_core::{face::*, light::*, render::*, ring::*, *};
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
    let (mut layer, black, mut map) = (vec![0; SCENE_LEN], vec![0; SCENE_LEN], vec![0u32; MAP_LEN]);
    let mut r = LightRenderer::new(LightConfig { rx: 108, ry: 80, band_h: 8 }, &mut layer, &black, Box::leak(Box::new(GRID)));
    let mut tex = Box::new(TEX);
    r.ring = Some(Ring::new(&mut map, &mut tex));
    let mut s = S { lcd: vec![0; (W * H) as usize], buf: vec![0; (W * H) as usize] };
    let shots = [(0.0, Mood::Listen), (0.0, Mood::Listen), (0.35, Mood::Listen), (0.35, Mood::Listen), (0.8, Mood::Listen), (1.0, Mood::Listen), (1.0, Mood::Listen), (0.8, Mood::Listen),
        (0.0, Mood::Think), (0.0, Mood::Think), (0.0, Mood::Done), (0.0, Mood::Cancel)];
    let (nx, ny) = (4, 3);
    let mut out = vec![0u8; (nx * ny * W * H * 3) as usize];
    let mut ms = 0.0;
    for (i, &(v, m)) in shots.iter().enumerate() {
        let i = i as i32;
        r.mood = m;
        let f = Face { emotion: Emotion::Neutral, eye_weight: 100, mouth_weight: (v * 60.0) as i32, offset_y: 0 };
        for _ in 0..80 { ms += 16.67; r.frame(&f, ms, v, &mut s); }
        for y in 0..H { for x in 0..W {
            let c = s.lcd[(y * W + x) as usize];
            let o = (((i / nx * H + y) * nx * W + i % nx * W + x) * 3) as usize;
            let (a, b, d) = ((c >> 11) as u32, (c >> 5 & 63) as u32, (c & 31) as u32);
            out[o] = (a * 255 / 31) as u8; out[o + 1] = (b * 255 / 63) as u8; out[o + 2] = (d * 255 / 31) as u8;
        } }
    }
    let mut f = std::fs::File::create(std::env::args().nth(1).unwrap()).unwrap();
    write!(f, "P6 {} {} 255\n", nx * W, ny * H).unwrap(); f.write_all(&out).unwrap();
}

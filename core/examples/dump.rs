use stackchan_core::{face::*, light::*, render::*, ring::*, *};
struct S { lcd: Vec<u16>, buf: Vec<u16> }
impl Sink for S { fn buffer(&mut self) -> &mut [u16] { &mut self.buf } fn flush(&mut self, w: &Window) { let r = w.rect; let n = (r.x1 - r.x0) as usize;
  for y in r.y0..r.y1 { let d = (y * W + r.x0) as usize; let s = (y - r.y0) as usize * n; self.lcd[d..d + n].copy_from_slice(&self.buf[s..s + n]); } } }
fn main() {
    use std::io::Write;
    let (mut layer, black, mut map) = (vec![0; SCENE_LEN], vec![0; SCENE_LEN], vec![0u32; MAP_LEN]);
    let mut tex = Box::new(TEX);
    let mut r = LightRenderer::new(LightConfig { rx: 108, ry: 80, band_h: 8 }, &mut layer, &black, Box::leak(Box::new(GRID)));
    r.ring = Some(Ring::new(&mut map , &mut tex));
    let ring = std::env::args().nth(2).is_none(); if !ring { r.ring = None; }
    let mut s = S { lcd: vec![0; 76800], buf: vec![0; 76800] };
    let mut o = std::io::BufWriter::new(std::fs::File::create(std::env::args().nth(1).unwrap()).unwrap());
    let mut ms = 5000.0f32;
    for (v, m) in [(0.0, Mood::Listen), (0.45, Mood::Listen), (1.0, Mood::Listen), (0.0, Mood::Think), (0.0, Mood::Done), (0.0, Mood::Cancel)] {
        r.mood = m;
        for f in 0..240 { ms += 16.67;
            let face = Face { emotion: Emotion::ALL[f / 40], eye_weight: 100, mouth_weight: if v > 0.0 { ((f / 11 * 37 % 80) as f32 * v) as i32 } else { 0 }, offset_y: 0 };
            r.frame(&face, ms, face.mouth_weight as f32 / 80.0, &mut s);
            if f % 24 > 15 { for p in &s.lcd { o.write_all(&p.to_le_bytes()).unwrap(); } }
        }
    }
}

//! 黒いままの所を飛ばすと、送る画素がどれだけ減るかを数える
use stackchan_core::{face::*, light::*, render::*, ring::*, *};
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
    let mut prev = s.lcd.clone();
    let mut ms = 5000.0;
    for (name, v, m) in [("静か", 0.0, Mood::Listen), ("小声", 0.45, Mood::Listen), ("大声", 1.0, Mood::Listen), ("考え中", 0.0, Mood::Think), ("完了", 0.0, Mood::Done), ("取消", 0.0, Mood::Cancel)] {
        r.mood = m;
        for (h, gap) in [(4, 12), (8, 12), (8, 24)] {
            let (mut sum, mut max, mut win, mut lit, n) = (0, 0, 0, 0, 400);
            for f in 0..n + 60 {
                ms += 16.67;
                let face = Face { emotion: Emotion::Neutral, eye_weight: 100, mouth_weight: if v > 0.0 { ((f / 11 * 37 % 80) as f64 * v) as i32 } else { 0 }, offset_y: 0 };
                r.frame(&face, ms, face.mouth_weight as f32 / 80.0, &mut s);
                if f < 60 { prev.copy_from_slice(&s.lcd); continue; }
                let (mut px, mut y) = (0, 0);
                while y < H {
                    let on = |x: i32| (y..(y + h).min(H)).any(|y| { let i = (y * W + x) as usize; s.lcd[i] | prev[i] != 0 });
                    let mut last = -1000; // 最後に光っていた位置
                    for x in 0..W { if on(x) { if x - last > gap { px += h; win += 1; } else { px += (x - last) * h; } last = x; } }
                    y += h;
                }
                lit += s.lcd.iter().filter(|&&c| c != 0).count();
                sum += px; max = max.max(px);
                prev.copy_from_slice(&s.lcd);
            }
            println!("{name} 帯{h}行 すき間{gap}: 平均 {} 最大 {} 画素 ({:.1}/{:.1}ms) 窓 {} 光っている {}", sum / n, max, (sum / n) as f64 * 0.4e-3, max as f64 * 0.4e-3, win / n, lit / n as usize);
        }
    }
}

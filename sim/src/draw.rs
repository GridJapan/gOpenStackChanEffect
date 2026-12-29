//! 画面用の簡単な描画（塗り・線・日本語の文字）。
use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use std::collections::HashMap;

pub struct Canvas<'a> { pub px: &'a mut [u32], pub w: i32, pub h: i32 }

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let f = |s: u32| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); ((x + (y - x) * t) as u32) << s };
    f(16) | f(8) | f(0)
}

impl Canvas<'_> {
    pub fn blend(&mut self, x: i32, y: i32, c: u32, a: f32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            let p = &mut self.px[(y * self.w + x) as usize];
            *p = mix(*p, c, a);
        }
    }
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32, a: f32) {
        for j in y..y + h { for i in x..x + w { self.blend(i, j, c, a); } }
    }
    pub fn frame(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32, a: f32) {
        self.rect(x, y, w, 1, c, a); self.rect(x, y + h - 1, w, 1, c, a);
        self.rect(x, y, 1, h, c, a); self.rect(x + w - 1, y, 1, h, c, a);
    }
    pub fn dot(&mut self, x: i32, y: i32, r: i32, c: u32, a: f32) {
        for j in -r..=r { for i in -r..=r { if i * i + j * j <= r * r { self.blend(x + i, y + j, c, a); } } }
    }
}

type Glyph = (i32, i32, i32, Vec<f32>, f32);

pub struct Text { font: FontVec, cache: HashMap<(char, u32), Glyph> }

impl Text {
    pub fn new() -> Result<Self, String> {
        let path = "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc";
        let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let font = FontVec::try_from_vec_and_index(data, 0).map_err(|e| e.to_string())?;
        Ok(Self { font, cache: HashMap::new() })
    }
    fn glyph(&mut self, ch: char, size: u32) -> &Glyph {
        let font = &self.font;
        self.cache.entry((ch, size)).or_insert_with(|| {
            let scale = PxScale::from(size as f32 * 1.3);
            let id = font.glyph_id(ch);
            let adv = font.as_scaled(scale).h_advance(id);
            match font.outline_glyph(id.with_scale(scale)) {
                Some(o) => {
                    let b = o.px_bounds();
                    let (w, h) = (b.width() as i32, b.height() as i32);
                    let mut v = vec![0.0; (w * h) as usize];
                    o.draw(|x, y, c| if (x as i32) < w && (y as i32) < h { v[(y as i32 * w + x as i32) as usize] = c });
                    (b.min.x as i32, b.min.y as i32, w, v, adv)
                }
                None => (0, 0, 0, Vec::new(), adv),
            }
        })
    }
    pub fn width(&mut self, s: &str, size: u32) -> i32 {
        s.chars().map(|c| self.glyph(c, size).4).sum::<f32>() as i32
    }
    /// y は文字の下端（ベースライン）
    pub fn put(&mut self, c: &mut Canvas, x: i32, y: i32, size: u32, color: u32, s: &str) -> i32 {
        let mut at = x as f32;
        for ch in s.chars() {
            let (gx, gy, w, v, adv) = self.glyph(ch, size);
            if *w > 0 {
                for (i, &a) in v.iter().enumerate() {
                    if a > 0.0 { c.blend(at as i32 + gx + i as i32 % w, y + gy + i as i32 / w, color, a.min(1.0)); }
                }
            }
            at += *adv;
        }
        at as i32
    }
    pub fn right(&mut self, c: &mut Canvas, x: i32, y: i32, size: u32, color: u32, s: &str) {
        let w = self.width(s, size);
        self.put(c, x - w, y, size, color, s);
    }
}

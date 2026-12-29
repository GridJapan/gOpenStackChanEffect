//! ガラスの輪。屈折の量と光り方は起動時に表にしておき、毎フレームは表を引くだけにする。
use crate::STRIDE;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GlassShape {
    pub r_out: i32,
    pub r_in: i32,
    /// 屈折の最大のずれ（画素）。PAD 未満にする
    pub refract: f32,
}

/// 1 行ぶんの範囲。中心からの距離が wi より大きく wo 以下の画素がガラス。
/// wi = -1 は穴の無い行、wo = -1 は空の行
#[derive(Clone, Copy, Default)]
pub struct Row {
    pub wo: i16,
    pub wi: i16,
    pub start: u32,
}

/// 1 画素ぶん。下位 16bit = 読む場所のずれ（i16・scene 上の距離）、上位 16bit = 足す明るさ 0..31
pub type Cell = u32;

pub const MAX_ROWS: usize = 241;

pub struct GlassLut<'a> {
    pub shape: GlassShape,
    pub rows: &'a [Row],
    pub cells: &'a [Cell],
}

/// 半径方向の位置 s（内縁 -1・中央 0・外縁 1）での、ずれ(画素)と明るさ(0..31)。
/// shaders/view.metal の glass_profile と同じ式にしておく
pub fn profile(shape: &GlassShape, dx: f32, dy: f32) -> (f32, f32, f32) {
    let d = libm::sqrtf(dx * dx + dy * dy).max(1e-3);
    let (ro, ri) = (shape.r_out as f32, shape.r_in as f32);
    let s = (d - (ro + ri) * 0.5) / ((ro - ri) * 0.5);
    let (nx, ny) = (dx / d, dy / d);
    let edge = (ro - d).min(d - ri).clamp(0.0, 1.0);
    let k = -shape.refract * libm::sinf(core::f32::consts::PI * s) * edge;
    let lit = -(nx * 0.6 + ny * 0.8); // 左上からの光
    let a = if s < 0.0 { -s } else { s };
    let sgn = if s < 0.0 { -1.0 } else { 1.0 };
    let rim = a * a * a * a * a * a * (6.0 + 12.0 * (lit * sgn).max(0.0));
    let t = (s - 0.35) / 0.16;
    let spec = libm::expf(-t * t) * lit.max(0.0) * lit.max(0.0) * 17.0;
    (nx * k, ny * k, ((1.5 + rim + spec) * edge).clamp(0.0, 31.0))
}

fn isqrt(v: i32) -> i32 {
    libm::sqrtf(v as f32) as i32
}

/// 表に要る画素数
pub fn cell_count(s: &GlassShape) -> usize {
    let mut n = 0;
    for dy in -s.r_out..=s.r_out {
        let (wo, wi) = row_width(s, dy);
        n += 2 * (wo - wi) as usize - (wi < 0) as usize;
    }
    n
}

fn row_width(s: &GlassShape, dy: i32) -> (i32, i32) {
    let wo = isqrt(s.r_out * s.r_out - dy * dy);
    let wi = if dy.abs() < s.r_in { isqrt(s.r_in * s.r_in - dy * dy) } else { -1 };
    (wo, wi)
}

pub fn build<'a>(shape: GlassShape, rows: &'a mut [Row], cells: &'a mut [Cell]) -> GlassLut<'a> {
    let n = (shape.r_out * 2 + 1) as usize;
    let mut at = 0usize;
    for i in 0..n {
        let dy = i as i32 - shape.r_out;
        let (wo, wi) = row_width(&shape, dy);
        rows[i] = Row { wo: wo as i16, wi: wi as i16, start: at as u32 };
        for dx in -wo..=wo {
            if wi >= 0 && dx.abs() <= wi { continue; }
            let (ox, oy, light) = profile(&shape, dx as f32, dy as f32);
            let off = libm::roundf(oy) as i32 * STRIDE + libm::roundf(ox) as i32;
            cells[at] = (off as i16 as u16 as u32) | ((light + 0.5) as u32) << 16;
            at += 1;
        }
    }
    GlassLut { shape, rows: &rows[..n], cells: &cells[..at] }
}

/// RGB565 に明るさを足して頭打ちにする
#[inline(always)]
pub fn add_light(c: u16, l: u32) -> u16 {
    let c = c as u32;
    let r = ((c >> 11) + l).min(31);
    let g = (((c >> 5) & 63) + l * 2).min(63);
    let b = ((c & 31) + l).min(31);
    (r << 11 | g << 5 | b) as u16
}

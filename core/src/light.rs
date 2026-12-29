//! 揺らめくやわらかい光。色の光の玉と帯を足し合わせ、縁を黒に溶かす。
//!
//! 光はなめらかなので 4 画素おきの格子で計算し、間を補間する。RGB565 の段は、ちらしで消す。
//! 格子は帯を送る合間に 1 行ずつ計算するので、CPU の計算と SPI の送信が重なる。
use crate::face::{self, Face, FaceCost};
use crate::render::{Sink, Window};
use crate::ring::{self, Mood, Ring};
use crate::{scene_index, Rect, H, SCREEN, W};
use core::cell::UnsafeCell;
use core::f32::consts::TAU;

/// 2 つの CPU が、範囲を分けて同時に書く置き場所
#[repr(transparent)]
pub struct Share<T>(UnsafeCell<T>);
unsafe impl<T: Send> Sync for Share<T> {}
impl<T> Share<T> {
    pub const fn new(v: T) -> Self { Self(UnsafeCell::new(v)) }
    pub fn from_mut(v: &mut T) -> &Self { unsafe { &*(v as *mut T as *const Self) } }
    pub fn ptr(&self) -> *mut T { self.0.get() }
    /// # Safety
    /// 同時に使う相手と、読み書きする範囲が重ならないこと
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn get(&self) -> &mut T { &mut *self.0.get() }
}

const CELL: i32 = 4;
/// 格子の行の上限と、1 つの仕事で計算する行の数。本体は内蔵メモリが少ないので、使う大きさに絞る（縦の半径 88 まで）
const MAX_ROWS: usize = if cfg!(target_arch = "xtensa") { 46 } else { 58 };
const ROWS_EACH: usize = 3;
/// 帯の上限。本体は帯の高さ 4 行まで、Mac は 2 行まで
const MAX_BANDS: usize = if cfg!(target_arch = "xtensa") { 60 } else { 120 };
pub const MAX_COLS: usize = 72;
/// 明るさ 1.0 の値。5bit の 31 段を 64 に分けた細かさ
const FULL: f32 = 1984.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LightConfig {
    /// 光の届く楕円の半径（画素）。どちらも 4 の倍数にする
    pub rx: i32,
    pub ry: i32,
    pub band_h: i32,
}

impl LightConfig {
    fn half_width(&self, dy: i32) -> i32 {
        let k = 1.0 - (dy * dy) as f32 / (self.ry * self.ry) as f32;
        if k <= 0.0 { 0 } else { (libm::ceilf(self.rx as f32 * libm::sqrtf(k) / CELL as f32) as i32 * CELL).min(self.rx) }
    }
    /// 1 フレームに送る画素数
    pub fn px(&self) -> u32 {
        let mut n = 0;
        self.bands(|r| n += r.area() as u32);
        n
    }
    /// 円の縁つきなら、円の全体を送る
    fn disc(&self, mut f: impl FnMut(Rect)) {
        let mut y = H / 2 - ring::R;
        while y < H / 2 + ring::R {
            let e = (y + self.band_h).min(H / 2 + ring::R);
            let near = if y < H / 2 && e > H / 2 { H / 2 } else if y >= H / 2 { y } else { e - 1 };
            let w = (Ring::half_width(near) + 3) / 4 * 4;
            f(Rect::new(W / 2 - w, y, W / 2 + w, e));
            y = e;
        }
    }
    fn bands(&self, mut f: impl FnMut(Rect)) {
        let mut y = -self.ry;
        while y < self.ry {
            let e = (y + self.band_h).min(self.ry);
            let near = if y <= 0 && e > 0 { 0 } else { y.abs().min((e - 1).abs()) };
            let w = self.half_width(near);
            f(Rect::new(W / 2 - w, H / 2 + y, W / 2 + w, H / 2 + e).clip(&SCREEN));
            y = e;
        }
    }
}

/// 光の玉: 色、半径、(横の速さ, 位相, 縦の速さ, 位相)、動く幅
const BLOBS: [([f32; 3], f32, [f32; 4], f32); 6] = [
    ([0.05, 0.62, 1.15], 0.86, [0.53, 0.0, 0.41, 1.0], 0.46), // 水色
    ([0.30, 0.16, 1.20], 0.92, [0.37, 2.1, 0.59, 0.4], 0.42), // 青紫
    ([1.10, 0.10, 0.62], 0.80, [0.47, 4.0, 0.33, 2.6], 0.50), // 紅
    ([1.05, 0.42, 0.16], 0.58, [0.61, 1.2, 0.49, 5.0], 0.52), // 橙
    ([0.04, 0.85, 0.66], 0.62, [0.43, 5.2, 0.67, 3.3], 0.54), // 青緑
    ([0.70, 0.22, 1.00], 0.70, [0.71, 3.1, 0.29, 0.9], 0.40), // 紫
];
/// 光の帯: 色、細かさ、流れる速さ、位相、太さの逆数
const WAVES: [([f32; 3], f32, f32, f32, f32); 3] = [
    ([0.30, 0.95, 1.20], 2.7, 1.25, 0.0, 1.0 / 0.050),
    ([1.20, 0.35, 0.85], 3.4, -1.05, 2.0, 1.0 / 0.060),
    ([0.62, 0.50, 1.25], 2.1, 0.85, 4.1, 1.0 / 0.085),
];

/// フレームごとに 1 度だけ決まる値
#[derive(Clone, Copy)]
struct Now {
    t: f32,
    level: f32,
    blobs: [(f32, f32, f32); BLOBS.len()],
}

#[derive(Clone, Copy)]
struct Col { u: f32, px: f32, warp: f32, edge: f32, wave: [f32; WAVES.len()] }

pub struct LightRenderer<'a> {
    pub cfg: LightConfig,
    /// 顔だけを黒地に描いた絵。明るさを不透明度として使う
    layer: &'a mut [u16],
    black: &'a [u16],
    face: Option<Face>,
    level: f32,
    tick: u32,
    pub(crate) first: bool,
    now: Now,
    cols: [Col; MAX_COLS],
    nodes: &'a Share<Grid>,
    cells: [Share<u32>; MAX_ROWS / ROWS_EACH + 1],
    bands: [Rect; MAX_BANDS],
    n_bands: usize,
    needs: [u32; MAX_BANDS],
    /// 行ごとの、光の端までの画素数。cfg が替わったときだけ作り直す
    half: [i16; H as usize],
    half_for: Option<LightConfig>,
    bands_ring: bool,
    parts: [Rect; 3],
    /// 円の縁の光。None なら中央の光だけを描く
    pub ring: Option<Ring<'a>>,
    pub mood: Mood,
    /// 割り算は実機で遅いので、起動時に表にする
    tone: [u16; TONE_N],
    glow: [f32; GLOW_N],
}

type Node = [u16; 3];
/// 光の格子。20KB あるので、置き場所は呼ぶ側が決める
pub type Grid = [[Node; MAX_COLS]; MAX_ROWS];
pub const GRID: Grid = [[[0; 3]; MAX_COLS]; MAX_ROWS];
const TONE_N: usize = 640;
const TONE_STEP: f32 = 128.0;
const GLOW_N: usize = 640;
const GLOW_STEP: f32 = 32.0;

impl<'a> LightRenderer<'a> {
    /// layer と black は SCENE_LEN 画素。black は 0 で埋めておく
    pub fn new(cfg: LightConfig, layer: &'a mut [u16], black: &'a [u16], grid: &'a mut Grid) -> Self {
        assert!((2 * cfg.ry / CELL + 2) as usize <= MAX_ROWS && (2 * cfg.rx / CELL + 2) as usize <= MAX_COLS, "光が大きすぎます");
        layer.fill(0);
        Self { cfg, layer, black, face: None, level: 0.0, tick: 0, first: true, now: Now { t: 0.0, level: 0.0, blobs: [(0.0, 0.0, 0.0); BLOBS.len()] },
               cols: [Col { u: 0.0, px: 0.0, warp: 0.0, edge: 0.0, wave: [0.0; WAVES.len()] }; MAX_COLS],
               nodes: Share::from_mut(grid), cells: core::array::from_fn(|_| Share::new(0)),
               bands: [Rect::default(); MAX_BANDS], n_bands: 0, needs: [0; MAX_BANDS], half: [0; H as usize], half_for: None, bands_ring: false, parts: [Rect::default(); 3], ring: None, mood: Mood::Listen,
               tone: core::array::from_fn(|i| tone(i as f32 / TONE_STEP)),
               // 端で 0 になるように、最後の値を引いておく
               glow: core::array::from_fn(|i| { let q = i as f32 / GLOW_STEP; 0.95 * (1.0 / (1.0 + q * q) - 1.0 / 401.0) }) }
    }

    /// 次のフレームで画面を黒に戻してから描く
    pub fn invalidate(&mut self) {
        self.first = true;
    }

    /// 1 フレームを 1 つの CPU で描く。ms は流れの時刻、voice は声の大きさ 0..1
    pub fn frame(&mut self, face: &Face, ms: f32, voice: f32, sink: &mut impl Sink) -> FaceCost {
        if self.first { self.clear(sink); }
        let cost = self.begin(face, ms, voice);
        let mut made = 0;
        for i in 0..self.bands() {
            // 早く送り始められるよう、この帯に要る仕事だけを済ませる
            let new = self.all_needs(i) & !made;
            made |= new;
            let mut cells = 0;
            for j in (0..self.jobs()).filter(|j| new >> j & 1 != 0) {
                self.job(j);
                if j < self.node_jobs() { cells += unsafe { *self.cells[j].ptr() }; }
            }
            let mut w = self.band(i, sink.buffer());
            w.cells = cells;
            if i + 1 == self.bands() { w.ring_texels = self.ring.as_ref().map_or(0, |r| r.texels()); }
            sink.flush(&w);
        }
        cost
    }

    /// 次のフレームの値を決める。2 つの CPU で描くときは、begin のあと job と band を、
    /// job_needs・band_needs が示す仕事を終えたものから呼ぶ。番号が違えば同時に呼んでよい
    pub fn begin(&mut self, face: &Face, ms: f32, voice: f32) -> FaceCost {
        let mut fd = [Rect::default(); 3];
        let cost = face::update(self.layer, self.black, self.face.as_ref(), face, &mut fd);
        self.face = Some(*face);
        self.parts = face.rects();
        self.level += (voice - self.level) * if voice > self.level { 0.16 } else { 0.06 };
        self.tick = self.tick.wrapping_add(1);
        let mood = self.mood;
        if let Some(r) = &mut self.ring { r.begin(ms, voice, mood); }
        self.now = self.now(ms / 1000.0);
        for i in 0..self.ncol() { self.cols[i] = self.col(i, &self.now); }
        if self.half_for != Some(self.cfg) || self.bands_ring != self.ring.is_some() {
            (self.half_for, self.bands_ring) = (Some(self.cfg), self.ring.is_some());
            for y in 0..H { self.half[y as usize] = self.cfg.half_width((y - H / 2).abs().min((y + 1 - H / 2).abs())) as i16; }
            self.layout();
        }
        cost
    }
    fn layout(&mut self) {
        let (cfg, list) = (self.cfg, &mut self.bands);
        let mut n = 0;
        let mut put = |r: Rect| if r.x1 > r.x0 { list[n] = r; n += 1; };
        if self.ring.is_some() { cfg.disc(&mut put) } else { cfg.bands(&mut put) }
        self.n_bands = n;
        for i in 0..n { self.needs[i] = self.find_needs(self.bands[i]); }
    }
    fn ncol(&self) -> usize { (2 * self.cfg.rx / CELL + 2) as usize }
    fn node_jobs(&self) -> usize { ((2 * self.cfg.ry / CELL + 2) as usize).div_ceil(ROWS_EACH) }
    /// 帯の前に済ませる仕事の数。光の格子、縁の形、縁の絵の順に番号を振る。32 以下
    pub fn jobs(&self) -> usize { self.node_jobs() + if self.ring.is_some() { 2 * ring::BLOCKS } else { 0 } }
    pub fn bands(&self) -> usize { self.n_bands }

    /// 仕事 i より先に終えておく仕事（1 ビットが 1 つ）
    pub fn job_needs(&self, i: usize) -> u32 {
        let shapes = self.node_jobs();
        if i < shapes + ring::BLOCKS { 0 } else { Ring::paint_needs(i - shapes - ring::BLOCKS) << shapes }
    }
    /// 帯 i より先に終えておく仕事
    pub fn band_needs(&self, i: usize) -> u32 { self.needs[i] }

    /// 帯 i の前に要る仕事のすべて。仕事が先に要る仕事も含む
    pub fn all_needs(&self, i: usize) -> u32 {
        (0..self.jobs()).filter(|j| self.needs[i] >> j & 1 != 0).fold(self.needs[i], |m, j| m | self.job_needs(j))
    }

    fn find_needs(&self, r: Rect) -> u32 {
        let top = H / 2 - self.cfg.ry;
        let mut m = 0;
        for y in r.y0..r.y1 {
            if y >= top && y < top + 2 * self.cfg.ry {
                let j = ((y - top) / CELL) as usize;
                m |= 1 << j / ROWS_EACH | 1 << (j + 1) / ROWS_EACH;
            }
            if let Some(g) = &self.ring { m |= g.row_needs(y) << self.node_jobs() + ring::BLOCKS; }
        }
        m
    }

    pub fn job(&self, i: usize) {
        let nodes = self.node_jobs();
        if i >= nodes {
            let (r, i) = (self.ring.as_ref().unwrap(), i - nodes);
            return if i < ring::BLOCKS { r.shape(i) } else { r.paint(i - ring::BLOCKS) };
        }
        let rows = (2 * self.cfg.ry / CELL + 2) as usize;
        let mut cells = 0;
        for j in i * ROWS_EACH..((i + 1) * ROWS_EACH).min(rows) {
            // 番号ごとに書く行が分かれている
            let row = unsafe { &mut *(self.nodes.ptr() as *mut [Node; MAX_COLS]).add(j) };
            cells += self.node_row(j as i32, &self.cols[..self.ncol()], &self.now, row);
        }
        unsafe { *self.cells[i].get() = cells; }
    }

    /// 帯 1 本を buf の先頭から描く
    pub fn band(&self, i: usize, buf: &mut [u16]) -> Window {
        let (r, cfg) = (self.bands[i], self.cfg);
        let w = (r.x1 - r.x0) as usize;
        let (left, top) = (W / 2 - cfg.rx, H / 2 - cfg.ry);
        let nodes = unsafe { &*self.nodes.ptr() };
        let (mut light_px, mut ring_px) = (0, 0);
        for y in r.y0..r.y1 {
            let line = &mut buf[(y - r.y0) as usize * w..][..w];
            // 円の縁つきのときは窓が光より広いので、光のある所だけ補間する
            let half = if self.ring.is_some() { line.fill(0); (self.half[y as usize] as i32).min((r.x1 - r.x0) / 2) } else { (r.x1 - r.x0) / 2 };
            if half > 0 {
                let (x, j) = (W / 2 - half, ((y - top) / CELL) as usize);
                blend_line(&nodes[j], &nodes[j + 1], (y - top) % CELL, ((x - left) / CELL) as usize, y, self.tick, &mut line[(x - r.x0) as usize..][..2 * half as usize]);
                light_px += 2 * half as u32;
            }
            if let Some(g) = &self.ring { ring_px += g.add(y, r.x0, self.tick, self.needs[i] >> self.node_jobs() + ring::BLOCKS, line); }
            for p in &self.parts {
                if y < p.y0 || y >= p.y1 { continue; }
                let (a, b) = (p.x0.max(r.x0), p.x1.min(r.x1));
                if a >= b { continue; }
                let src = &self.layer[scene_index(a, y)..][..(b - a) as usize];
                for (d, &m) in line[(a - r.x0) as usize..].iter_mut().zip(src) { *d = over(*d, m); }
            }
        }
        Window { rect: r, light_px, ring_px, ..Default::default() }
    }

    pub fn clear(&mut self, sink: &mut impl Sink) {
        let mut y = 0;
        while y < H {
            let r = Rect::new(0, y, W, (y + self.cfg.band_h).min(H));
            sink.buffer()[..r.area() as usize].fill(0);
            sink.flush(&Window { rect: r, ..Default::default() });
            y = r.y1;
        }
        self.first = false;
    }

    fn now(&self, t: f32) -> Now {
        let sway = 0.75 + 0.45 * self.level;
        let blobs = core::array::from_fn(|i| {
            let (_, r, [a, b, c, d], amp) = BLOBS[i];
            let size = r * (0.94 + 0.10 * sin(t * 0.9 + i as f32 * 1.7) + 0.10 * self.level);
            (amp * sway * sin(t * a * 1.5 + b), amp * sway * sin(t * c * 1.5 + d), 1.0 / (size * size))
        });
        Now { t, level: self.level, blobs }
    }

    /// 横の位置だけで決まる値。格子の列ごとに 1 度だけ計算する
    fn col(&self, i: usize, n: &Now) -> Col {
        let u = (i as i32 * CELL - self.cfg.rx) as f32 / self.cfg.rx as f32;
        let t = n.t;
        let belly = (1.0 - u * u).max(0.0);
        let amp = (0.13 + 0.36 * n.level) * belly;
        Col {
            u,
            px: (i as i32 * CELL - self.cfg.rx) as f32,
            warp: 0.20 * sin(2.4 * u - 0.9 * t) + 0.09 * sin(4.3 * u + 1.4 * t),
            edge: 0.045 * sin(3.1 * u + 1.3 * t),
            wave: core::array::from_fn(|k| {
                let (_, f, s, p, _) = WAVES[k];
                amp * (sin(f * u + s * t * 1.6 + p) + 0.45 * sin(1.9 * f * u - s * t * 1.1 + p * 2.0))
            }),
        }
    }

    /// 格子 1 行の色。計算した格子の数を返す
    #[inline(never)]
    #[cfg_attr(target_arch = "xtensa", link_section = ".rwtext")]
    fn node_row(&self, j: i32, cols: &[Col], n: &Now, out: &mut [Node; MAX_COLS]) -> u32 {
        let v = (j * CELL - self.cfg.ry) as f32 / self.cfg.ry as f32;
        let t = n.t;
        let warp = 0.20 * sin(2.7 * v + 1.1 * t) + 0.09 * sin(4.7 * v - 0.8 * t + 1.0);
        let edge = 0.045 * sin(2.8 * v - 1.1 * t + 2.0);
        let gain = 0.70 + 0.34 * n.level;
        let py = (j * CELL - self.cfg.ry) as f32;
        let mut count = 0;
        for (c, o) in cols.iter().zip(out.iter_mut()) {
            // 縁のゆらぎ。1.11 以上を掛け、補間で 1 格子ぶんにじんでも送る窓の内側で消えるようにする
            let m = 1.0 - (c.u * c.u + v * v) * (1.20 + c.edge + edge);
            if m <= 0.0 { *o = [0; 3]; continue; }
            count += 1;
            let (x, y) = (c.u + warp, v + c.warp);
            let (mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32);
            for (&(bx, by, k), (col, ..)) in n.blobs.iter().zip(&BLOBS) {
                let (dx, dy) = (x - bx, y - by);
                let w = 1.0 - (dx * dx + dy * dy) * k;
                if w > 0.0 {
                    let w = w * w;
                    r += col[0] * w; g += col[1] * w; b += col[2] * w;
                }
            }
            for (&wy, (col, _, _, _, th)) in c.wave.iter().zip(&WAVES) {
                let d = v - wy;
                // どちらも 0 以上で、i32 に収まる
                let i = unsafe { (d.abs() * th * GLOW_STEP).to_int_unchecked::<i32>() } as usize;
                if i >= GLOW_N { continue; }
                let w = self.glow[i];
                r += col[0] * w; g += col[1] * w; b += col[2] * w;
            }
            let m = if m > 0.588 { 1.0 } else { m * 1.7 };
            // 顔が読めるように、目と口のまわりだけ光を抑える
            let (ex, ey) = ((c.px.abs() - 70.0) * (1.0 / 34.0), (py + 16.0) * (1.0 / 34.0));
            let (mx, my) = (c.px * (1.0 / 66.0), (py - 26.0) * (1.0 / 34.0));
            let (e, q) = (1.0 - ex * ex - ey * ey, 1.0 - mx * mx - my * my);
            let e = if e > q { e } else { q };
            let shade = if e > 0.0 { 1.0 - 0.50 * e * (2.0 - e) } else { 1.0 };
            let k = m * m * (3.0 - 2.0 * m) * gain * shade;
            let f = |x: f32| self.tone[(unsafe { (x * k * TONE_STEP).to_int_unchecked::<i32>() } as usize).min(TONE_N - 1)];
            *o = [f(r), f(g), f(b)];
        }
        count
    }
}

/// 明るいほど白へ寄せて頭打ちにする
#[inline(always)]
fn tone(x: f32) -> u16 {
    let x2 = x * (1.0 + 0.9 * x);
    (x2 / (0.55 + x2) * FULL) as u16
}

/// 範囲が i32 に収まる値の切り捨て。libm の floorf は実機では関数呼び出しになって遅い
#[inline(always)]
pub(crate) fn floor(x: f32) -> f32 {
    let i = unsafe { x.to_int_unchecked::<i32>() } as f32;
    if i > x { i - 1.0 } else { i }
}

#[inline(always)]
pub(crate) fn sin(x: f32) -> f32 {
    // 放物線の近似。色の動きには十分で、libm より速い
    let k = x * (1.0 / TAU);
    let f = k - floor(k) - 0.5;
    let y = 8.0 * f * (2.0 * f.abs() - 1.0);
    y * (0.775 + 0.225 * y.abs())
}

/// ちらしの表（8x8 Bayer、0..63）
pub(crate) const BAYER: [[u8; 8]; 8] = {
    let mut m = [[0u8; 8]; 8];
    let mut y = 0;
    while y < 8 {
        let mut x = 0;
        while x < 8 {
            let (mut v, mut b, q) = (0, 0, x ^ y);
            while b < 3 {
                v = v << 2 | ((q >> b & 1) << 1 | (y >> b & 1));
                b += 1;
            }
            m[y][x] = v as u8;
            x += 1;
        }
        y += 1;
    }
    m
};

/// 格子 2 行から 1 行ぶんの画素を補間する。col0 は左端の格子の番号、line の長さは CELL の倍数。
/// 赤と青は 1 語にまとめて同時に進める
#[inline(never)]
#[cfg_attr(target_arch = "xtensa", link_section = ".rwtext")]
fn blend_line(up: &[Node; MAX_COLS], down: &[Node; MAX_COLS], fy: i32, col0: usize, y: i32, tick: u32, line: &mut [u16]) {
    let (fa, fb) = ((CELL - fy) as u32, fy as u32);
    let d = &BAYER[((y as u32).wrapping_add(tick * 3) & 7) as usize];
    // ちらしの値を、足すだけの形にしておく
    let q: [[(u32, u32); 4]; 2] = core::array::from_fn(|h| core::array::from_fn(|k| {
        let q = d[(h * 4 + k + (tick * 5) as usize) & 7] as u32 * 16;
        (q | q << 16, q >> 1)
    }));
    let n = line.len() / 4;
    let (up, down) = (&up[col0..col0 + n + 1], &down[col0..col0 + n + 1]);
    let mix = |a: &Node, b: &Node| {
        ((a[0] as u32 | (a[2] as u32) << 16) * fa + (b[0] as u32 | (b[2] as u32) << 16) * fb, a[1] as u32 * fa + b[1] as u32 * fb)
    };
    let (mut rb0, mut g0) = mix(&up[0], &down[0]);
    let mut half = col0 & 1; // 帯の左端が変わっても、画面上の同じ場所には同じちらしを当てる
    for ((px, a), b) in line.chunks_exact_mut(4).zip(&up[1..]).zip(&down[1..]) {
        let (rb1, g1) = mix(a, b);
        let (srb, sg) = (rb1.wrapping_sub(rb0), g1.wrapping_sub(g0));
        let (mut rb, mut g) = (rb0 << 2, g0 << 2);
        let q = &q[half];
        let mut put = |p: &mut u16, k: usize| {
            let (c, h) = (rb.wrapping_add(q[k].0), g.wrapping_add(q[k].1));
            *p = ((c << 1 & 0xF800) | (h >> 4 & 0x07E0) | c >> 26) as u16;
            rb = rb.wrapping_add(srb);
            g = g.wrapping_add(sg);
        };
        let [p0, p1, p2, p3] = px else { unreachable!() };
        put(p0, 0); put(p1, 1); put(p2, 2); put(p3, 3);
        (rb0, g0) = (rb1, g1);
        half ^= 1;
    }
}

/// 白い顔を重ねる。m は黒地に描いた白の明るさ
#[inline(always)]
fn over(c: u16, m: u16) -> u16 {
    let a = (m >> 5 & 63) as u32;
    if a == 0 { return c; }
    if a >= 63 { return 0xFFFF; }
    let c = c as u32;
    let f = |v: u32, top: u32| v + (top - v) * a / 63;
    (f(c >> 11, 31) << 11 | f(c >> 5 & 63, 63) << 5 | f(c & 31, 31)) as u16
}

//! 変わった所だけを帯ごとに描いて送る。
use crate::face::{self, Face, FaceCost};
use crate::glass::{add_light, GlassLut};
use crate::{scene_index, Rect, H, SCREEN, W};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Strategy {
    /// 毎回、全画面を送る
    Full,
    /// 変わった所をまとめて囲む矩形 1 つを送る
    Bbox,
    /// 帯ごとに、変わった左右の範囲だけを送る
    Spans,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    pub strategy: Strategy,
    /// 帯の高さ（行）
    pub band_h: i32,
    /// 同じ帯の中で、これ以下のすき間なら 1 つにまとめて送る（画素）
    pub merge_gap: i32,
    /// 送る範囲の揃え。CoreS3 の LCD は 1、CO5300 の AMOLED は 2
    pub align: i32,
}

/// 送った窓 1 つの内訳。見積もりに使う
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub rect: Rect,
    pub copy_px: u32,
    pub glass_px: u32,
}

/// 送り先。実機では buffer() が空いた DMA バッファを返し、flush() が転送を始める
pub trait Sink {
    fn buffer(&mut self) -> &mut [u16];
    fn flush(&mut self, w: &Window);
}

const MAX_SPANS: usize = 8;

pub struct Renderer<'a> {
    pub cfg: Config,
    pub glass: GlassLut<'a>,
    scene: &'a mut [u16],
    bg: &'a [u16],
    face: Option<Face>,
    center: Option<(i32, i32)>,
    first: bool,
}

impl<'a> Renderer<'a> {
    pub fn new(cfg: Config, glass: GlassLut<'a>, scene: &'a mut [u16], bg: &'a [u16]) -> Self {
        scene.copy_from_slice(bg);
        Self { cfg, glass, scene, bg, face: None, center: None, first: true }
    }

    pub fn scene(&self) -> &[u16] {
        self.scene
    }

    /// 次のフレームで全画面を送り直す
    pub fn invalidate(&mut self) {
        self.first = true;
    }

    pub fn frame(&mut self, face: &Face, center: Option<(i32, i32)>, sink: &mut impl Sink) -> FaceCost {
        let mut fd = [Rect::default(); 3];
        let cost = face::update(self.scene, self.bg, self.face.as_ref(), face, &mut fd);
        // 顔の変化は、屈折のぶんだけ外側のガラスにも映る
        let reach = libm::ceilf(self.glass.shape.refract) as i32;
        for r in fd.iter_mut() {
            if !r.is_empty() { *r = r.inflate(reach).clip(&SCREEN); }
        }
        let rings = if self.center != center { [self.center, center] } else { [None, None] };
        let strategy = if self.first { Strategy::Full } else { self.cfg.strategy };

        let bbox = if strategy == Strategy::Bbox {
            let ro = self.glass.shape.r_out;
            let mut b = Rect::default();
            for r in fd.iter() { b = b.union(r); }
            for (x, y) in rings.iter().flatten() {
                b = b.union(&Rect::new(x - ro, y - ro, x + ro + 1, y + ro + 1));
            }
            b.clip(&SCREEN)
        } else {
            SCREEN
        };

        let mut y = 0;
        while y < H {
            let band = Rect::new(0, y, W, (y + self.cfg.band_h).min(H));
            let mut spans = [Rect::default(); MAX_SPANS];
            let n = match strategy {
                Strategy::Spans => self.band_spans(&band, &fd, &rings, &mut spans),
                _ => { spans[0] = bbox.clip(&band); 1 }
            };
            for s in &spans[..n] {
                let r = self.aligned(*s);
                if r.is_empty() { continue; }
                let w = draw_window(self.scene, &self.glass, center, r, sink.buffer());
                sink.flush(&w);
            }
            y = band.y1;
        }
        self.face = Some(*face);
        self.center = center;
        self.first = false;
        cost
    }

    fn aligned(&self, r: Rect) -> Rect {
        let a = self.cfg.align;
        if a <= 1 || r.is_empty() { return r; }
        let up = |v: i32| (v + a - 1) / a * a;
        Rect::new(r.x0 / a * a, r.y0 / a * a, up(r.x1), up(r.y1)).clip(&SCREEN)
    }

    /// 帯の中で変わった範囲を集め、左から並べて近いものをまとめる
    fn band_spans(&self, band: &Rect, face: &[Rect; 3], rings: &[Option<(i32, i32)>; 2], out: &mut [Rect; MAX_SPANS]) -> usize {
        let mut n = 0;
        let mut push = |r: Rect| {
            let r = r.clip(band);
            if !r.is_empty() { out[n] = r; n += 1; }
        };
        for r in face { push(*r); }
        let ro = self.glass.shape.r_out;
        for (cx, cy) in rings.iter().flatten() {
            let (mut left, mut right) = (Rect::default(), Rect::default());
            for y in band.y0.max(cy - ro)..band.y1.min(cy + ro + 1) {
                let row = self.glass.rows[(y - cy + ro) as usize];
                let (wo, wi) = (row.wo as i32, (row.wi as i32).max(0));
                left = left.union(&Rect::new(cx - wo, y, cx - wi + (row.wi < 0) as i32, y + 1));
                right = right.union(&Rect::new(cx + wi + (row.wi >= 0) as i32, y, cx + wo + 1, y + 1));
            }
            push(left);
            push(right);
        }
        for i in 1..n {
            let mut j = i;
            while j > 0 && out[j - 1].x0 > out[j].x0 { out.swap(j - 1, j); j -= 1; }
        }
        if n == 0 { return 0; }
        let mut m = 0;
        for i in 1..n {
            if out[i].x0 - out[m].x1 <= self.cfg.merge_gap { out[m] = out[m].union(&out[i]); }
            else { m += 1; out[m] = out[i]; }
        }
        m + 1
    }
}

/// 窓 1 つを buf に詰めて描く
fn draw_window(scene: &[u16], g: &GlassLut, center: Option<(i32, i32)>, r: Rect, buf: &mut [u16]) -> Window {
    let w = (r.x1 - r.x0) as usize;
    let mut glass_px = 0u32;
    let ro = g.shape.r_out;
    for y in r.y0..r.y1 {
        let line = &mut buf[(y - r.y0) as usize * w..][..w];
        let base = scene_index(r.x0, y);
        let row = match center {
            Some((cx, cy)) if (y - cy).abs() <= ro => Some((cx, g.rows[(y - cy + ro) as usize])),
            _ => None,
        };
        let Some((cx, row)) = row else {
            line.copy_from_slice(&scene[base..base + w]);
            continue;
        };
        let (wo, wi) = (row.wo as i32, row.wi as i32);
        // ガラスの左右 2 区間。穴の無い行は 1 区間
        let segs = if wi < 0 {
            [(cx - wo, cx + wo + 1, row.start as i32), (0, 0, 0)]
        } else {
            [(cx - wo, cx - wi, row.start as i32), (cx + wi + 1, cx + wo + 1, row.start as i32 + wo - wi)]
        };
        let mut x = r.x0;
        for (a, b, start) in segs {
            let (s, e) = (a.max(x), b.min(r.x1));
            if s >= e { continue; }
            let (i0, i1) = ((x - r.x0) as usize, (s - r.x0) as usize);
            line[i0..i1].copy_from_slice(&scene[base + i0..base + i1]);
            let n = (e - s) as usize;
            let cells = &g.cells[(start + s - a) as usize..][..n];
            for (k, (d, &c)) in line[i1..i1 + n].iter_mut().zip(cells).enumerate() {
                let at = (base + i1 + k) as isize + (c as u16 as i16) as isize;
                *d = add_light(scene[at as usize], c >> 16);
            }
            glass_px += n as u32;
            x = e;
        }
        let i = (x - r.x0) as usize;
        line[i..].copy_from_slice(&scene[base + i..base + w]);
    }
    Window { rect: r, copy_px: r.area() as u32 - glass_px, glass_px }
}

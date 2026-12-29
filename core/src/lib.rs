//! スタックちゃん（CoreS3・320x240・RGB565）の描画本体。
//! no_std・ヒープなし・毎フレームの処理は整数だけ。Mac と実機で同じコードを使う。
#![no_std]
#![cfg_attr(target_arch = "xtensa", feature(asm_experimental_arch))]

pub mod face;
pub mod light;
pub mod render;
pub mod ring;

pub const W: i32 = 320;
pub const H: i32 = 240;
/// 屈折で画面の外を読んでも範囲判定が要らないように、絵の周りに付ける余白
pub const PAD: i32 = 16;
/// 余白込みの 1 行の長さ
pub const STRIDE: i32 = W + PAD * 2;
/// 余白込みの画素数
pub const SCENE_LEN: usize = (STRIDE * (H + PAD * 2)) as usize;

#[inline(always)]
pub fn scene_index(x: i32, y: i32) -> usize {
    ((y + PAD) * STRIDE + x + PAD) as usize
}

/// 半開区間 [x0,x1) x [y0,y1)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
    pub fn area(&self) -> i32 {
        if self.is_empty() { 0 } else { (self.x1 - self.x0) * (self.y1 - self.y0) }
    }
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() { return *o; }
        if o.is_empty() { return *self; }
        Rect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }
    pub fn clip(&self, o: &Rect) -> Rect {
        Rect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1))
    }
    pub fn inflate(&self, n: i32) -> Rect {
        Rect::new(self.x0 - n, self.y0 - n, self.x1 + n, self.y1 + n)
    }
}

pub const SCREEN: Rect = Rect::new(0, 0, W, H);

//! sim/src/world.rs の顔の動きを、本体用に f32 で書いたもの。数値は同じ
use libm::sinf;
use stackchan_core::face::{Emotion, Face};

pub struct Rng(pub u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    pub fn range(&mut self, a: i32, b: i32) -> i32 {
        a + (self.next() % (b - a + 1) as u64) as i32
    }
}

pub struct Scenario {
    rng: Rng,
    next_blink: i32,
    blink_end: i32,
    next_mouth: i32,
    mouth_open: bool,
    face: Face,
}

impl Scenario {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let next_blink = rng.range(300, 5200);
        Self { rng, next_blink, blink_end: 0, next_mouth: 0, mouth_open: false,
               face: Face { emotion: Emotion::Neutral, eye_weight: 100, mouth_weight: 0, offset_y: 0 } }
    }
    pub fn at(&mut self, ms: i32, talking: bool) -> Face {
        if ms >= self.next_blink {
            self.blink_end = ms + 200;
            self.next_blink = ms + 5200 + self.rng.range(0, 500);
            self.face.emotion = Emotion::ALL[self.rng.range(0, 5) as usize];
        }
        self.face.eye_weight = if ms < self.blink_end { 25 } else { self.face.emotion.eye().0 };
        if ms >= self.next_mouth {
            self.next_mouth = ms + 180;
            self.mouth_open = !self.mouth_open;
            self.face.mouth_weight = if !talking { 0 } else if self.mouth_open { self.rng.range(40, 80) } else { self.rng.range(0, 20) };
        }
        let step = (ms / 600 * 600) as f32;
        let breath = (sinf(step / 6600.0 * core::f32::consts::TAU) * 16.0) as i32;
        self.face.offset_y = breath * 16 / 100;
        self.face
    }
}

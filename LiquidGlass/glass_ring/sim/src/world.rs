//! 絵の材料と動き。背景、顔の動き、ガラスの動き、首のサーボ。
use stackchan_core::face::{Emotion, Face};
use stackchan_core::{H, PAD, SCENE_LEN, STRIDE};

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    /// a 以上 b 以下
    pub fn range(&mut self, a: i32, b: i32) -> i32 {
        a + (self.next() % (b - a + 1) as u64) as i32
    }
}

pub fn rgb565(r: f32, g: f32, b: f32) -> u16 {
    let q = |v: f32, m: f32| (v.clamp(0.0, 1.0) * m + 0.5) as u16;
    q(r, 31.0) << 11 | q(g, 63.0) << 5 | q(b, 31.0)
}

pub fn rgb888(c: u16) -> u32 {
    let (r, g, b) = ((c >> 11) as u32, ((c >> 5) & 63) as u32, (c & 31) as u32);
    (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | (b << 3 | b >> 2)
}

/// 夜の色のにじみに細い斜め線を重ねた背景。線は屈折の効きを見るため
pub fn background() -> Vec<u16> {
    let blobs = [
        (40.0, 30.0, 120.0, [0.05, 0.42, 0.62]),
        (290.0, 60.0, 130.0, [0.62, 0.16, 0.42]),
        (170.0, 250.0, 150.0, [0.16, 0.20, 0.66]),
        (20.0, 220.0, 90.0, [0.02, 0.46, 0.36]),
    ];
    let mut v = Vec::with_capacity(SCENE_LEN);
    for y in 0..H + PAD * 2 {
        for x in 0..STRIDE {
            let (x, y) = ((x - PAD) as f32, (y - PAD) as f32);
            let mut c = [0.03, 0.04, 0.09];
            for (bx, by, r, col) in blobs {
                let d = ((x - bx).powi(2) + (y - by).powi(2)) / (r * r);
                for i in 0..3 { c[i] += col[i] * (-d * 1.6f32).exp(); }
            }
            let line = (1.0 - ((x + y * 0.6).rem_euclid(20.0) - 10.0).abs()).max(0.0) * 0.10;
            v.push(rgb565(c[0] + line, c[1] + line, c[2] + line));
        }
    }
    v
}

/// 60 分の 1 秒ごとに進める顔とガラスの動き。数値は公式ファームウェアの blink / breath / speaking に合わせた
pub struct Scenario {
    rng: Rng,
    pub speed: f64,
    phase: (f64, f64),
    next_blink: f64,
    blink_end: f64,
    next_mouth: f64,
    mouth_open: bool,
    face: Face,
}

impl Scenario {
    pub fn new(seed: u64, speed: f64) -> Self {
        let mut rng = Rng(seed);
        let phase = (rng.range(0, 628) as f64 / 100.0, rng.range(0, 628) as f64 / 100.0);
        let next_blink = rng.range(300, 5200) as f64;
        Self { rng, speed, phase, next_blink, blink_end: 0.0, next_mouth: 0.0, mouth_open: false,
               face: Face { emotion: Emotion::Neutral, eye_weight: 100, mouth_weight: 0, offset_y: 0 } }
    }
    /// ms 時点の顔とガラスの中心
    pub fn at(&mut self, ms: f64, emotion: Option<Emotion>, talking: bool) -> (Face, (i32, i32)) {
        if ms >= self.next_blink {
            self.blink_end = ms + 200.0;
            self.next_blink = ms + 5200.0 + self.rng.range(0, 500) as f64;
            if emotion.is_none() { self.face.emotion = Emotion::ALL[self.rng.range(0, 5) as usize]; }
        }
        if let Some(e) = emotion { self.face.emotion = e; }
        self.face.eye_weight = if ms < self.blink_end { 25 } else { self.face.emotion.eye().0 };
        if ms >= self.next_mouth {
            self.next_mouth = ms + 180.0;
            self.mouth_open = !self.mouth_open;
            self.face.mouth_weight = match (talking, self.mouth_open) {
                (false, _) => 0,
                (true, true) => self.rng.range(40, 80),
                (true, false) => self.rng.range(0, 20),
            };
        }
        let step = (ms / 600.0).floor() * 600.0;
        // 呼吸の幅 16 は位置の単位で、画素では 16% にあたる
        let breath = ((step / 6600.0 * std::f64::consts::TAU).sin() * 16.0) as i32;
        self.face.offset_y = breath * 16 / 100;
        let t = ms * 0.06 * self.speed;
        let cx = 160.0 + 40.0 * (t * 0.05 + self.phase.0).sin();
        let cy = 120.0 + 20.0 * (t * 0.03 + self.phase.1).cos();
        (self.face, (cx.round() as i32, cy.round() as i32))
    }
}

/// 首のサーボ 1 軸。公式ファームウェアの servo.cpp と同じく、速さ 0..1000 をばねの強さに直して 50Hz で進める
pub struct Servo {
    min: f64,
    max: f64,
    target: f64,
    angle: f64,
    vel: f64,
    omega: f64,
}

impl Servo {
    pub fn yaw() -> Self { Self::new(-1280.0, 1280.0, 0.0) }
    pub fn pitch() -> Self { Self::new(30.0, 870.0, 200.0) }
    fn new(min: f64, max: f64, angle: f64) -> Self {
        Self { min, max, target: angle, angle, vel: 0.0, omega: 13.0 }
    }
    pub fn target(&self) -> f64 { self.target }
    pub fn move_to(&mut self, angle: f64, speed: f64) {
        let s = (speed / 1000.0).clamp(0.0, 1.0);
        self.omega = (10.0 + s * s * 640.0f64).sqrt();
        self.target = angle.clamp(self.min, self.max);
    }
    /// 20ms 進める（臨界減衰の厳密解）
    pub fn tick(&mut self) {
        let (dt, w) = (0.02, self.omega);
        let x = self.angle - self.target;
        let b = self.vel + w * x;
        let e = (-w * dt).exp();
        self.angle = self.target + (x + b * dt) * e;
        self.vel = (b - w * (x + b * dt)) * e;
    }
    /// 度。サーボの 1 段（0.3125 度）に丸める
    pub fn degrees(&self) -> f64 {
        (self.angle / 3.125).trunc() * 0.3125
    }
}

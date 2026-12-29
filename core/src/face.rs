//! 公式ファームウェア 1.6 系の既定の顔（skins/default）と同じ寸法・同じ動き方の顔。
use crate::{scene_index, Rect, H, SCREEN, W};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Emotion {
    Neutral,
    Happy,
    Angry,
    Sad,
    Doubt,
    Sleepy,
}

impl Emotion {
    pub const ALL: [Emotion; 6] = [
        Emotion::Neutral, Emotion::Happy, Emotion::Angry, Emotion::Sad, Emotion::Doubt, Emotion::Sleepy,
    ];
    /// (目の開き 0..100, cos*4096, sin*4096)。角度は eyes.cpp の setEmotion と同じ
    pub const fn eye(self) -> (i32, i32, i32) {
        match self {
            Emotion::Neutral => (100, 4096, 0),
            Emotion::Happy => (72, -3712, 1731),  // 155 度
            Emotion::Angry => (70, 2896, 2896),   // 45 度
            Emotion::Sad => (70, 3138, -2633),    // -40 度
            Emotion::Doubt => (75, 4096, 0),
            Emotion::Sleepy => (35, 4080, -357),  // -5 度
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Face {
    pub emotion: Emotion,
    /// 目の開き 0..100（まばたき中は 25）
    pub eye_weight: i32,
    /// 口の開き 0..100
    pub mouth_weight: i32,
    /// 顔全体の上下（画素）
    pub offset_y: i32,
}

fn map(v: i32, a: i32, b: i32, c: i32, d: i32) -> i32 {
    c + (v - a) * (d - c) / (b - a)
}

const EYE_SIZE: i32 = 20; // size=0 のときの直径（8..32 の中央）

impl Face {
    fn eye_rect(&self, left: bool) -> Rect {
        let cx = W / 2 + if left { -70 } else { 70 };
        let cy = H / 2 - 16 + self.offset_y;
        let r = EYE_SIZE / 2 + 1;
        Rect::new(cx - r, cy - r, cx + r, cy + r)
    }
    fn mouth_dim(&self) -> (i32, i32, i32) {
        let w = self.mouth_weight;
        (map(w, 0, 100, 90, 60), map(w, 0, 100, 6, 50), map(w, 0, 100, 0, 16))
    }
    fn mouth_rect(&self) -> Rect {
        let (w, h, _) = self.mouth_dim();
        let (cx, cy) = (W / 2, H / 2 + 26 + self.offset_y);
        Rect::new(cx - w / 2 - 1, cy - h / 2 - 1, cx + w / 2 + 1, cy + h / 2 + 1)
    }
    /// 部品ごとの外接矩形（左目・右目・口）
    pub fn rects(&self) -> [Rect; 3] {
        [self.eye_rect(true), self.eye_rect(false), self.mouth_rect()]
    }
}

/// 顔の描き直しにかかった画素数。見積もりに使う
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct FaceCost {
    /// 背景に戻した画素
    pub restore: u32,
    /// 内か外かを四隅だけで決めた画素
    pub flat: u32,
    /// 輪郭にかかり、4x4 に分けて判定した画素
    pub edge: u32,
}

/// 顔が変わった部品だけを scene に描き直し、変わった矩形を dirty に入れる
pub fn update(scene: &mut [u16], bg: &[u16], prev: Option<&Face>, now: &Face, dirty: &mut [Rect; 3]) -> FaceCost {
    let nr = now.rects();
    let mut cost = FaceCost::default();
    for i in 0..3 {
        dirty[i] = Rect::default();
        let area = match prev {
            Some(p) => {
                let same = p.offset_y == now.offset_y
                    && if i == 2 { p.mouth_weight == now.mouth_weight }
                       else { p.eye_weight == now.eye_weight && p.emotion == now.emotion };
                if same { continue; }
                p.rects()[i].union(&nr[i])
            }
            None => nr[i],
        };
        let area = area.clip(&SCREEN);
        for y in area.y0..area.y1 {
            let a = scene_index(area.x0, y);
            let n = (area.x1 - area.x0) as usize;
            scene[a..a + n].copy_from_slice(&bg[a..a + n]);
        }
        let r = nr[i].clip(&SCREEN);
        match i {
            0 | 1 => draw_eye(scene, r, now, i == 0, &mut cost),
            _ => draw_mouth(scene, r, now, &mut cost),
        }
        cost.restore += area.area() as u32;
        dirty[i] = area;
    }
    cost
}

/// 凸な図形を白で塗る。座標は 1/8 画素単位。
/// 四隅が全部内側なら中も内側なので、4x4 に分けて数えるのは輪郭の画素だけでよい
fn fill(scene: &mut [u16], r: Rect, cx8: i32, cy8: i32, cost: &mut FaceCost, inside: impl Fn(i32, i32) -> bool) {
    for y in r.y0..r.y1 {
        let py = y * 8 - cy8;
        let col = |x: i32| inside(x * 8 - cx8, py) as i32 + inside(x * 8 - cx8, py + 8) as i32;
        let mut left = col(r.x0);
        for x in r.x0..r.x1 {
            let right = col(x + 1);
            let corners = left + right;
            left = right;
            if corners == 0 || corners == 4 {
                cost.flat += 1;
                if corners == 4 { scene[scene_index(x, y)] = 0xFFFF; }
                continue;
            }
            cost.edge += 1;
            let mut c = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    c += inside(x * 8 + sx * 2 + 1 - cx8, py + sy * 2 + 1) as i32;
                }
            }
            let p = &mut scene[scene_index(x, y)];
            *p = to_white(*p, c);
        }
    }
}

#[inline]
fn to_white(c: u16, a: i32) -> u16 {
    let (r, g, b) = ((c >> 11) as i32, ((c >> 5) & 63) as i32, (c & 31) as i32);
    let f = |v: i32, m: i32| (v + (m - v) * a / 16) as u16;
    (f(r, 31) << 11) | (f(g, 63) << 5) | f(b, 31)
}

fn draw_eye(scene: &mut [u16], r: Rect, f: &Face, left: bool, cost: &mut FaceCost) {
    let cx8 = (W / 2 + if left { -70 } else { 70 }) * 8;
    let cy8 = (H / 2 - 16 + f.offset_y) * 8;
    let rad = EYE_SIZE * 4;
    let (_, cos, sin) = f.emotion.eye();
    let sin = if left { sin } else { -sin };
    // まぶた: 目の箱を上から (100-weight)% 隠す
    let lid = -rad + 2 * rad * (100 - f.eye_weight) / 100;
    fill(scene, r, cx8, cy8, cost, |x, y| {
        // 目の座標系へ戻す（y だけあればよい）
        let ly = (-sin * x + cos * y) >> 12;
        x * x + y * y <= rad * rad && ly >= lid
    });
}

fn draw_mouth(scene: &mut [u16], r: Rect, f: &Face, cost: &mut FaceCost) {
    let (w, h, rad) = f.mouth_dim();
    let (hw, hh, rr) = (w * 4, h * 4, rad * 8);
    fill(scene, r, W / 2 * 8, (H / 2 + 26 + f.offset_y) * 8, cost, |x, y| {
        let (x, y) = (x.abs(), y.abs());
        if x > hw || y > hh { return false; }
        let (dx, dy) = (x - (hw - rr), y - (hh - rr));
        dx <= 0 || dy <= 0 || dx * dx + dy * dy <= rr * rr
    });
}

//! 閉域ループ。設定を少しずつ変えて測り、目標の fps を守れる中で光が最も大きくなるものを探し続ける。
use crate::device::Device;
use crate::eval::{self, Params, Report, Work};
use crate::world::Rng;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 声の大きさ。声が大きいほど光は明るく大きく揺れ、口の描き直しも増える
pub const VOICES: [f64; 4] = [0.0, 0.35, 0.7, 1.0];
pub const NAMES: [&str; 4] = ["静か", "小声", "会話", "大声"];
const BANDS: [i32; 10] = [2, 4, 6, 8, 10, 12, 16, 20, 24, 30];
const WORKERS: usize = 6;
const PER_WORKER: usize = 4;
/// これだけ続けて更新が無ければ、次の声の大きさへ移る
const PATIENCE: u32 = 25;
const FRAMES: usize = 600;
/// 最良の候補は、この数の違う動きすべてで上限に収まることを確かめる
const MOTIONS: u64 = 8;

pub fn start_params() -> Params {
    Params { rx: 96, ry: 72, band_h: 16 }
}

#[derive(Clone, Copy)]
pub struct Best {
    pub p: Params,
    pub r: Report,
}

#[derive(Clone, Copy)]
pub struct Point {
    pub px: u32,
    pub worst_ms: f64,
    pub ok: bool,
}

#[derive(Default)]
pub struct State {
    pub level: usize,
    pub round: u32,
    pub generation: u64,
    pub evals: u64,
    pub stale: u32,
    pub best: [Option<Best>; VOICES.len()],
    /// 直近に試した設定（画面の散布図用）
    pub points: std::collections::VecDeque<Point>,
    pub log: Vec<String>,
}

pub fn mutate(p: &Params, rng: &mut Rng) -> Params {
    let mut q = *p;
    for _ in 0..rng.range(1, 3) {
        match rng.range(0, 2) {
            0 => q.rx += rng.range(-3, 3) * 4,
            1 => q.ry += rng.range(-3, 3) * 4,
            _ => q.band_h = BANDS[rng.range(0, BANDS.len() as i32 - 1) as usize],
        }
    }
    // 目と口が収まり、横長の形を保つ範囲
    q.rx = q.rx.clamp(96, 140);
    q.ry = q.ry.clamp(72, 112).clamp((q.rx * 2 / 3 + 3) / 4 * 4, q.rx * 4 / 5 / 4 * 4);
    q
}

fn better(a: &Best, b: &Best) -> bool {
    let (x, y) = (a.p.px(), b.p.px());
    x > y || (x == y && a.r.worst_ms < b.r.worst_ms - 1e-6)
}

/// 1 つ目の動きで上限に収まり、今の最良より小さくない候補だけ、残りの動きでも測る
fn measure(dev: &Device, w: &mut Work, p: &Params, seed: u64, voice: f64, base_px: u32) -> Report {
    let mut r = eval::run(dev, w, p, seed, voice, FRAMES);
    if p.px() < base_px { return r; }
    for i in 1..MOTIONS {
        if r.worst_ms > dev.budget_ms() { break; }
        r.worst_ms = r.worst_ms.max(eval::run(dev, w, p, seed + i, voice, FRAMES).worst_ms);
    }
    r
}

pub fn run_loop(dev: Arc<Device>, st: Arc<Mutex<State>>, stop: Arc<AtomicBool>, pause: Arc<AtomicBool>, out: std::path::PathBuf) {
    let mut csv = std::fs::OpenOptions::new().create(true).append(true).open(out.join("loop_光.csv")).expect("loop_光.csv");
    let mut rng = Rng(1);
    let mut works: Vec<Work> = (0..WORKERS).map(|_| Work::new()).collect();
    let limit = dev.budget_ms();
    while !stop.load(Ordering::Relaxed) {
        if pause.load(Ordering::Relaxed) { std::thread::sleep(Duration::from_millis(100)); continue; }
        let (level, base, round) = { let s = st.lock().unwrap(); (s.level, s.best[s.level], s.round) };
        let base_p = base.map(|b| b.p).unwrap_or_else(start_params);
        let voice = VOICES[level];
        let seed = 1 + round as u64 * MOTIONS;
        let base_px = base.map_or(0, |b| b.p.px());
        let jobs: Vec<Vec<Params>> = (0..WORKERS).map(|w| (0..PER_WORKER).map(|i| {
            if w == 0 && i == 0 { base_p } else { mutate(&base_p, &mut rng) }
        }).collect()).collect();
        let results: Vec<Best> = std::thread::scope(|s| {
            let hs: Vec<_> = jobs.iter().zip(works.iter_mut()).map(|(ps, w)| {
                let dev = &dev;
                s.spawn(move || ps.iter()
                    .map(|p| Best { p: *p, r: measure(dev, w, p, seed, voice, base_px) }).collect::<Vec<_>>())
            }).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        let mut s = st.lock().unwrap();
        s.generation += 1;
        s.evals += results.len() as u64;
        // 先頭は今の最良を今回の動きで測り直したもの。枠を超えたら最良から外す
        let mut top = base;
        if let (Some(_), Some(first)) = (base, results.first()) {
            let r = Report { worst_ms: first.r.worst_ms.max(base.unwrap().r.worst_ms), ..first.r };
            top = (r.worst_ms <= limit).then_some(Best { p: first.p, r });
        }
        let held = top.is_some();
        for b in &results {
            let ok = b.r.worst_ms <= limit;
            s.points.push_back(Point { px: b.p.px(), worst_ms: b.r.worst_ms, ok });
            if s.points.len() > 1500 { s.points.pop_front(); }
            if ok && top.is_none_or(|t| better(b, &t)) { top = Some(*b); }
        }
        let changed = match (&base, &top) { (Some(a), Some(b)) => a.p != b.p, (None, Some(_)) => true, _ => false };
        if changed {
            let b = top.unwrap();
            let _ = writeln!(csv, "{},{},{},{},{},{},{},{:.3},{:.3}", round, s.generation, voice, b.p.rx, b.p.ry,
                b.p.band_h, b.p.px(), b.r.worst_ms, b.r.avg_ms);
            let line = format!("{}世代  {}  光 {}画素  最長 {:.2}ms{}", s.generation, NAMES[level], b.p.px(), b.r.worst_ms,
                if base.is_some() && !held { "（新しい動きで枠を超え、選び直し）" } else { "" });
            s.log.push(line);
            if s.log.len() > 200 { s.log.remove(0); }
            s.stale = 0;
        } else {
            s.stale += 1;
        }
        // 枠を超えて代わりも無いときは、小さくしてやり直す
        if top.is_none() && base.is_some() {
            let mut p = base_p;
            p.rx = (p.rx - 4).max(96);
            p.ry = (p.ry - 4).max(72);
            top = Some(Best { p, r: Report { worst_ms: 0.0, ..Default::default() } });
        }
        s.best[level] = top;
        if s.stale >= PATIENCE {
            s.stale = 0;
            s.points.clear();
            s.level += 1;
            if s.level == VOICES.len() { s.level = 0; s.round += 1; }
        }
        drop(s);
        std::thread::sleep(Duration::from_millis(60)); // Mac を占有しない
    }
}

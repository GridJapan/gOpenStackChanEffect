mod app;
mod device;
mod draw;
mod eval;
mod gpu;
mod record;
mod search;
mod window;
mod world;

use device::{Device, SimSink};
use eval::{Params, Work};
use stackchan_core::{H, W};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HELP: &str = "使い方: stackchan-sim <命令>
  view  [--display 名前] [--seconds 秒] [--fps 数]   画面を出し、最適化ループを回す（既定は LINK、60fps）
                                          --ring を付けると円の縁つき（学習は止める）
  loop  [--seconds 秒]                    画面なしで最適化ループだけを回す（既定 30 秒）
  bench                                   光の大きさごとに 1 フレームの時間を出す
  check                                   帯の分け方を変えても絵が同じで、光の外が黒のままかを確かめる
  record <フォルダ> [--seconds 秒]       学習を最初から走らせて mp4 を 4 本撮る（既定 100 秒）
  shot  <ファイル.png> [--seconds 秒]     画面を画像に書き出す";

fn opt(args: &[String], k: &str) -> Option<String> {
    args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    if let Err(e) = real_main() { eprintln!("エラー: {e}"); std::process::exit(1); }
}

fn real_main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let out = root.join("out");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let mut dev = Device::load(&root.join("device.conf"))?;
    if let Some(f) = opt(&args, "--fps") { dev.target_fps = f.parse().map_err(|e| format!("--fps: {e}"))?; }
    let seconds = opt(&args, "--seconds").map(|s| s.parse::<u64>().map_err(|e| format!("--seconds: {e}"))).transpose()?;
    match args.first().map(String::as_str) {
        Some("check") => check(&dev),
        Some("bench") => bench(&dev),
        Some("loop") => {
            let l = Loop::start(&dev, &out);
            std::thread::sleep(Duration::from_secs(seconds.unwrap_or(30)));
            l.stop(&out)
        }
        Some("view") => {
            let l = Loop::start(&dev, &out);
            let mut a = app::App::new(Box::leak(Box::new(dev)), l.st.clone())?;
            a.ring = args.iter().any(|a| a == "--ring");
            l.pause.store(a.ring, std::sync::atomic::Ordering::Relaxed);
            let r = window::run(a, &opt(&args, "--display").unwrap_or("LINK".into()), l.pause.clone(), seconds);
            l.stop(&out)?;
            r
        }
        Some("record") => {
            let dir = PathBuf::from(args.get(1).ok_or(HELP)?);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let l = Loop::start(&dev, &dir);
            let mut a = app::App::new(Box::leak(Box::new(dev)), l.st.clone())?;
            a.ring = args.iter().any(|a| a == "--ring");
            l.pause.store(a.ring, std::sync::atomic::Ordering::Relaxed);
            record::run(&mut a, &dir, seconds.unwrap_or(100))?;
            l.stop(&dir)
        }
        Some("shot") => {
            let path = args.get(1).ok_or(HELP)?;
            let l = Loop::start(&dev, &out);
            let mut a = app::App::new(Box::leak(Box::new(dev)), l.st.clone())?;
            a.ring = args.iter().any(|a| a == "--ring");
            l.pause.store(a.ring, std::sync::atomic::Ordering::Relaxed);
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(seconds.unwrap_or(5)) {
                a.step(t0.elapsed().as_secs_f64() * 1000.0);
                std::thread::sleep(Duration::from_millis(8));
            }
            let mut px = vec![0; (app::WIN_W * app::WIN_H) as usize];
            a.compose(&mut px);
            save_png(Path::new(path), app::WIN_W as u32, app::WIN_H as u32, &px)?;
            l.stop(&out)
        }
        _ => { println!("{HELP}"); Ok(()) }
    }
}

struct Loop { st: Arc<Mutex<search::State>>, stop: Arc<AtomicBool>, pause: Arc<AtomicBool>, h: std::thread::JoinHandle<()> }

impl Loop {
    fn start(dev: &Device, out: &Path) -> Self {
        let st = Arc::new(Mutex::new(search::State::default()));
        let (stop, pause) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (d, s, q, p, o) = (Arc::new(dev.clone()), st.clone(), stop.clone(), pause.clone(), out.to_path_buf());
        let h = std::thread::spawn(move || search::run_loop(d, s, q, p, o));
        Self { st, stop, pause, h }
    }
    fn stop(self, out: &Path) -> Result<(), String> {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.h.join().map_err(|_| "ループが異常終了しました")?;
        let s = self.st.lock().unwrap();
        let mut t = String::from("声\t光の画素\t横の半径\t縦の半径\t帯の高さ\t最長ms\t平均ms\tCPU%\tSPI%\n");
        for (i, b) in s.best.iter().enumerate() {
            let Some(b) = b else { continue };
            t += &format!("{}\t{}\t{}\t{}\t{}\t{:.2}\t{:.2}\t{:.0}\t{:.0}\n", search::NAMES[i], b.p.px(), b.p.rx, b.p.ry,
                b.p.band_h, b.r.worst_ms, b.r.avg_ms, b.r.cpu_pct, b.r.spi_pct);
        }
        println!("{}世代 {}通り\n{t}", s.generation, s.evals);
        std::fs::write(out.join("best_光.tsv"), t).map_err(|e| e.to_string())
    }
}

fn save_png(p: &Path, w: u32, h: u32, px: &[u32]) -> Result<(), String> {
    let f = std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    let d: Vec<u8> = px.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8]).collect();
    e.write_header().and_then(|mut w| w.write_image_data(&d)).map_err(|e| e.to_string())
}

/// 帯の高さを変えた 2 つの描き方を毎フレーム比べ、光の範囲の外が黒のままかも見る
fn check(dev: &Device) -> Result<(), String> {
    let mut rng = world::Rng(99);
    let (mut a, mut b) = (Work::new(), Work::new());
    let mut frames = 0;
    for case in 0..40u64 {
        let mut p: Params = search::start_params();
        for _ in 0..12 { p = search::mutate(&p, &mut rng); }
        let q = Params { band_h: if p.band_h == 30 { 2 } else { 30 }, ..p };
        let (mut ra, mut rb) = (a.renderer(&p), b.renderer(&q));
        let (mut sa, mut sb) = (SimSink::new(dev), SimSink::new(dev));
        let mut sc = world::Scenario::new(case);
        for f in 0..300 {
            let ms = f as f64 * 16.667;
            let (face, v) = sc.at(ms, None, search::VOICES[case as usize % 4]);
            let ms = ms as f32 + case as f32 * 7000.0;
            sa.begin(); sb.begin();
            ra.frame(&face, ms, v, &mut sa);
            rb.frame(&face, ms, v, &mut sb);
            for y in 0..H { for x in 0..W {
                let i = (y * W + x) as usize;
                if sa.lcd[i] != sb.lcd[i] { return Err(format!("{case}番目 {p:?} の {f} フレーム目、({x},{y}) が帯の分け方で違います")); }
                let (u, v) = ((x - W / 2) as f64 / p.rx as f64, (y - H / 2) as f64 / p.ry as f64);
                let in_face = face.rects().iter().any(|r| x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1);
                if u * u + v * v > 1.12 && !in_face && sa.lcd[i] != 0 { return Err(format!("{case}番目 {p:?} の {f} フレーム目、光の外 ({x},{y}) が黒ではありません")); }
            } }
            frames += 1;
        }
    }
    println!("合格: {frames} フレーム x {} 画素、40 通りの設定", W * H);
    check_ring(dev)
}

/// 円の縁つき。全部の仕事を先に済ませた絵と、本体のように帯の直前に要る仕事だけを済ませた絵を比べる。
/// 仕事の依存が足りなければ、前のフレームの値が残って絵が変わる
fn check_ring(dev: &Device) -> Result<(), String> {
    use stackchan_core::render::Sink;
    let (mut a, mut b) = (Work::new(), Work::new());
    let mut frames = 0;
    for (case, band_h) in [4, 8, 16, 30].into_iter().enumerate() {
        let p = Params { rx: 108, ry: 80, band_h: 8 };
        let (mut ra, mut rb) = (a.ringed(&p), b.ringed(&Params { band_h, ..p }));
        let (mut sa, mut sb) = (SimSink::new(dev), SimSink::new(dev));
        let mut sc = world::Scenario::new(case as u64);
        for f in 0..600 {
            let ms = f as f64 * 16.667;
            let (face, v) = sc.at(ms, None, search::VOICES[case]);
            let ms = ms as f32 + case as f32 * 7000.0;
            use stackchan_core::ring::Mood::*;
            let mood = [Listen, Think, Done, Cancel][f / 150];
            (ra.mood, rb.mood) = (mood, mood);
            sa.begin(); sb.begin();
            if f == 0 { ra.clear(&mut sa); }
            ra.begin(&face, ms, v);
            for j in 0..ra.jobs() { ra.job(j); }
            for i in 0..ra.bands() { let w = ra.band(i, sa.buffer()); sa.flush(&w); }
            rb.frame(&face, ms, v, &mut sb);
            for i in 0..(W * H) as usize {
                let (x, y) = (i as i32 % W, i as i32 / W);
                if sa.lcd[i] != sb.lcd[i] { return Err(format!("円の縁つき 帯 {band_h} 行の {f} フレーム目、({x},{y}) が仕事の順番で違います {:04x} {:04x}", sa.lcd[i], sb.lcd[i])); }
                let r = stackchan_core::ring::R + 1;
                if (x - W / 2).pow(2) + (y - H / 2).pow(2) > r * r && sa.lcd[i] != 0 { return Err(format!("円の縁つき {f} フレーム目、円の外 ({x},{y}) が黒ではありません")); }
            }
            frames += 1;
        }
    }
    println!("合格: 円の縁つき {frames} フレーム");
    Ok(())
}

fn bench(dev: &Device) -> Result<(), String> {
    let mut w = Work::new();
    println!("横/縦\t声\t画素\t格子\t平均ms\t最長ms\tCPU%\tSPI%");
    for (rx, ry) in [(100, 72), (116, 84), (124, 88)] {
        let p = Params { rx, ry, band_h: 8 };
        for (i, v) in search::VOICES.into_iter().enumerate() {
            let r = eval::run(dev, &mut w, &p, 1, v, 600);
            println!("{rx}/{ry}\t{}\t{}\t{:.0}\t{:.2}\t{:.2}\t{:.0}\t{:.0}", search::NAMES[i], p.px(), r.cells, r.avg_ms, r.worst_ms, r.cpu_pct, r.spi_pct);
        }
    }
    for (i, v) in search::VOICES.into_iter().enumerate() {
        let r = eval::run_ring(dev, &mut w, &Params { rx: 108, ry: 80, band_h: 8 }, 1, v, 600);
        println!("円の縁つき\t{}\t{:.0}\t{:.0}\t{:.2}\t{:.2}\t{:.0}\t{:.0}\t縁 {:.1}ms 点 {:.0}", search::NAMES[i], r.coverage_pct / 100.0 * (W * H) as f64, r.cells, r.avg_ms, r.worst_ms, r.cpu_pct, r.spi_pct, r.ring_ms, r.texels);
    }
    Ok(())
}

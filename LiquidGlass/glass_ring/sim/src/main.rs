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
use stackchan_core::render::Strategy;
use stackchan_core::{H, SCENE_LEN, W};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HELP: &str = "使い方: stackchan-sim <命令>
  view  [--display 名前] [--seconds 秒]   画面を出し、最適化ループを回す（既定は LINK）
  loop  [--seconds 秒]                    画面なしで最適化ループだけを回す（既定 30 秒）
  bench                                   送り方 3 通りを速さごとに比べる
  check                                   部分更新の絵が、毎回全部描いた絵と 1 画素も違わないかを確かめる
  record <フォルダ> [--seconds 秒]       学習を最初から走らせて mp4 を 3 本撮る（既定 100 秒）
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
    let dev = Device::load(&root.join("device.conf"))?;
    let seconds = opt(&args, "--seconds").map(|s| s.parse::<u64>().map_err(|e| format!("--seconds: {e}"))).transpose()?;
    let bg = world::background();
    match args.first().map(String::as_str) {
        Some("check") => check(&dev, &bg),
        Some("bench") => bench(&dev, &bg),
        Some("loop") => {
            let l = Loop::start(&dev, &bg, &out);
            std::thread::sleep(Duration::from_secs(seconds.unwrap_or(30)));
            l.stop(&out)
        }
        Some("view") => {
            let l = Loop::start(&dev, &bg, &out);
            let a = app::App::new(Box::leak(Box::new(dev)), Box::leak(bg.into_boxed_slice()), l.st.clone())?;
            let r = window::run(a, &opt(&args, "--display").unwrap_or("LINK".into()), l.pause.clone(), seconds);
            l.stop(&out)?;
            r
        }
        Some("record") => {
            let dir = PathBuf::from(args.get(1).ok_or(HELP)?);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let l = Loop::start(&dev, &bg, &dir);
            let mut a = app::App::new(Box::leak(Box::new(dev)), Box::leak(bg.into_boxed_slice()), l.st.clone())?;
            record::run(&mut a, &dir, seconds.unwrap_or(100))?;
            l.stop(&dir)
        }
        Some("shot") => {
            let path = args.get(1).ok_or(HELP)?;
            let l = Loop::start(&dev, &bg, &out);
            let mut a = app::App::new(Box::leak(Box::new(dev)), Box::leak(bg.into_boxed_slice()), l.st.clone())?;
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
    fn start(dev: &Device, bg: &[u16], out: &Path) -> Self {
        let st = Arc::new(Mutex::new(search::State::default()));
        let (stop, pause) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (d, b, s, q, p, o) = (Arc::new(dev.clone()), Arc::new(bg.to_vec()), st.clone(), stop.clone(), pause.clone(), out.to_path_buf());
        let h = std::thread::spawn(move || search::run_loop(d, b, s, q, p, o));
        Self { st, stop, pause, h }
    }
    fn stop(self, out: &Path) -> Result<(), String> {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.h.join().map_err(|_| "ループが異常終了しました")?;
        let s = self.st.lock().unwrap();
        let mut t = String::from("速さ\tガラス画素\t外半径\t内半径\t帯の高さ\tすき間\t最長ms\t平均ms\tCPU%\tSPI%\t内蔵メモリKB\n");
        for (i, b) in s.best.iter().enumerate() {
            let Some(b) = b else { continue };
            t += &format!("{}\t{}\t{}\t{}\t{}\t{}\t{:.2}\t{:.2}\t{:.0}\t{:.0}\t{}\n", search::SPEEDS[i], b.p.glass_px(), b.p.shape.r_out, b.p.shape.r_in,
                b.p.cfg.band_h, b.p.cfg.merge_gap, b.r.worst_ms, b.r.avg_ms, b.r.cpu_pct, b.r.spi_pct, b.p.sram_bytes() / 1024);
        }
        println!("{}世代 {}通り\n{t}", s.generation, s.evals);
        std::fs::write(out.join("best.tsv"), t).map_err(|e| e.to_string())
    }
}

fn save_png(p: &Path, w: u32, h: u32, px: &[u32]) -> Result<(), String> {
    let f = std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(png::ColorType::Rgb);
    let d: Vec<u8> = px.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8]).collect();
    e.write_header().and_then(|mut w| w.write_image_data(&d)).map_err(|e| e.to_string())
}

/// 部分更新で積み重ねた画面と、同じフレームを全画面で描いた絵を毎フレーム比べる
fn check(dev: &Device, bg: &[u16]) -> Result<(), String> {
    let mut rng = world::Rng(99);
    let (mut a, mut b) = (Work::new(), Work::new());
    let mut frames = 0;
    for case in 0..60u64 {
        let mut p: Params = search::start_params();
        for _ in 0..8 { p = search::mutate(&p, &mut rng); }
        p.cfg.strategy = if case % 3 == 0 { Strategy::Bbox } else { Strategy::Spans };
        p.cfg.align = 1 + (case % 2) as i32;
        let full = Params { cfg: stackchan_core::render::Config { strategy: Strategy::Full, ..p.cfg }, ..p };
        let (mut ra, mut rb) = (a.renderer(&p, bg), b.renderer(&full, bg));
        let (mut sa, mut sb) = (SimSink::new(dev), SimSink::new(dev));
        let mut sc = world::Scenario::new(case, 1.0 + (case % 12) as f64);
        for f in 0..400 {
            let (face, c) = sc.at(f as f64 * 16.667, None, case % 4 != 0);
            let c = (f % 150 < 120).then_some(c); // ガラスの出し入れも混ぜる
            sa.begin(); sb.begin();
            ra.frame(&face, c, &mut sa);
            rb.frame(&face, c, &mut sb);
            let bad = sa.lcd.iter().zip(&sb.lcd).filter(|(x, y)| x != y).count();
            if bad > 0 { return Err(format!("{case}番目の設定 {p:?} の {f} フレーム目で {bad} 画素違います")); }
            frames += 1;
        }
    }
    println!("一致: {frames} フレーム x {} 画素、60 通りの設定（違い 0）", W * H);
    Ok(())
}

fn bench(dev: &Device, bg: &[u16]) -> Result<(), String> {
    let gpu = gpu::Gpu::new(16, 16)?;
    let mut w = Work::new();
    let mut p = search::start_params();
    p.shape.r_out = 100; p.shape.r_in = 78;
    println!("ガラス 外 {} / 内 {} 半径、{} 画素、内蔵メモリ {} KB", p.shape.r_out, p.shape.r_in, p.glass_px(), p.sram_bytes() / 1024);
    println!("動き\t送り方\t平均ms\t最長ms\t平均fps(上限{})\t送信量%\t窓\tCPU%\tSPI%", dev.target_fps);
    for speed in search::SPEEDS {
        for (n, s) in [("全画面", Strategy::Full), ("矩形1つ", Strategy::Bbox), ("帯ごと", Strategy::Spans)] {
            p.cfg.strategy = s;
            let r = eval::run(dev, bg, &mut w, &p, 1, speed, 1200);
            println!("x{speed}\t{n}\t{:.2}\t{:.2}\t{:.1}\t{:.1}\t{:.1}\t{:.0}\t{:.0}", r.avg_ms, r.worst_ms,
                (1000.0 / r.avg_ms).min(dev.target_fps), r.coverage_pct, r.windows, r.cpu_pct, r.spi_pct);
        }
    }
    // 描画本体そのものを Mac で走らせた時間（コードを直したときの前後比較に使う）
    p.cfg.strategy = Strategy::Spans;
    let t = Instant::now();
    for _ in 0..5 { eval::run(dev, bg, &mut w, &p, 1, 1.0, 1200); }
    println!("Mac での描画本体: 1 フレーム {:.1} us", t.elapsed().as_secs_f64() * 1e6 / 6000.0);
    // 画質
    let mut r = w.renderer(&p, bg);
    let mut sink = SimSink::new(dev);
    let mut sc = world::Scenario::new(1, 1.0);
    let (mut sum, mut min) = (0.0, f64::MAX);
    for f in 0..60 {
        let (face, c) = sc.at(f as f64 * 100.0, None, true);
        sink.begin();
        r.frame(&face, Some(c), &mut sink);
        let q = gpu.psnr(r.scene(), &sink.lcd, &p.shape, c);
        sum += q; min = min.min(q);
    }
    assert_eq!(r.scene().len(), SCENE_LEN);
    println!("画質（丸めない計算との差・ガラス部分）: 平均 {:.1} dB、最低 {min:.1} dB", sum / 60.0);
    Ok(())
}

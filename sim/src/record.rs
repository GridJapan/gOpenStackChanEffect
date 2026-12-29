//! 学習の様子を mp4 に撮る。学習は実時間で進め、画面を 60fps で ffmpeg に渡す。
use crate::app::{App, WIN_H, WIN_W};
use stackchan_core::{H, W};
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const FPS: u64 = 60;
/// 早送りの倍率
const LAPSE: u64 = 8;
/// 学習の経過の部分（x, y, 幅, 高さ）
const PANEL: (i32, i32, i32, i32) = (968, 568, 952, 602);
const ZOOM: i32 = 4;
/// 左側の、本体の立体表示の幅
const BODY_W: i32 = 960;

struct Clip { ff: Child, name: String }

impl Clip {
    fn new(dir: &Path, name: &str, w: i32, h: i32, rate: &str) -> Result<Self, String> {
        let ff = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "bgr0", "-s", &format!("{w}x{h}"), "-r", &FPS.to_string(), "-i", "-",
                   "-c:v", "h264_videotoolbox", "-b:v", rate, "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
            .arg(dir.join(name)).stdin(Stdio::piped()).spawn().map_err(|e| format!("ffmpeg: {e}"))?;
        Ok(Self { ff, name: name.into() })
    }
    fn write(&mut self, px: &[u32]) -> Result<(), String> {
        let b = unsafe { std::slice::from_raw_parts(px.as_ptr() as *const u8, px.len() * 4) };
        self.ff.stdin.as_mut().unwrap().write_all(b).map_err(|e| format!("{}: {e}", self.name))
    }
    fn finish(mut self) -> Result<(), String> {
        drop(self.ff.stdin.take());
        let s = self.ff.wait().map_err(|e| e.to_string())?;
        if s.success() { Ok(()) } else { Err(format!("{}: ffmpeg が失敗しました", self.name)) }
    }
}

pub fn run(app: &mut App, dir: &Path, seconds: u64) -> Result<(), String> {
    let mut full = Clip::new(dir, "1_学習の全体.mp4", WIN_W, WIN_H, "14M")?;
    let mut lapse = Clip::new(dir, "2_学習の経過_8倍速.mp4", PANEL.2, PANEL.3, "14M")?;
    let mut lcd = Clip::new(dir, "3_揺らめく光.mp4", W * ZOOM, H * ZOOM, "3800k")?;
    let mut body = Clip::new(dir, "4_本体の動き.mp4", BODY_W, WIN_H, "6M")?;
    let mut side = vec![0u32; (BODY_W * WIN_H) as usize];
    let mut px = vec![0u32; (WIN_W * WIN_H) as usize];
    let mut crop = vec![0u32; (PANEL.2 * PANEL.3) as usize];
    let mut big = vec![0u32; (W * H * ZOOM * ZOOM) as usize];
    let t0 = Instant::now();
    let mut late = 0;
    for f in 0..seconds * FPS {
        let at = Duration::from_micros(f * 1_000_000 / FPS);
        match at.checked_sub(t0.elapsed()) { Some(d) => std::thread::sleep(d), None => late += 1 }
        app.step(at.as_secs_f64() * 1000.0);
        app.compose(&mut px);
        if f < 60 * FPS { full.write(&px)?; }
        if f % LAPSE == 0 {
            for y in 0..PANEL.3 as usize {
                let s = (y + PANEL.1 as usize) * WIN_W as usize + PANEL.0 as usize;
                let w = PANEL.2 as usize;
                crop[y * w..(y + 1) * w].copy_from_slice(&px[s..s + w]);
            }
            lapse.write(&crop)?;
        }
        if f < 30 * FPS {
            for (d, s) in side.chunks_exact_mut(BODY_W as usize).zip(px.chunks_exact(WIN_W as usize)) { d.copy_from_slice(&s[..BODY_W as usize]); }
            body.write(&side)?;
        }
        if f < 55 * FPS {
            for (i, p) in big.iter_mut().enumerate() {
                let (x, y) = (i as i32 % (W * ZOOM) / ZOOM, i as i32 / (W * ZOOM) / ZOOM);
                *p = app.lcd()[(y * W + x) as usize];
            }
            lcd.write(&big)?;
        }
    }
    println!("撮影 {:.1} 秒、遅れたフレーム {late} / {}", t0.elapsed().as_secs_f64(), seconds * FPS);
    full.finish()?; lapse.finish()?; lcd.finish()?; body.finish()
}

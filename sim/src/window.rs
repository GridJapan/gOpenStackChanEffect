//! 枠なしの窓を、名前で選んだディスプレイの上半分に出す。前面のアプリは切り替えない。
use stackchan_core::ring::Mood;
use crate::app::{App, WIN_H, WIN_W};
use objc::runtime::Object;
use objc::{class, msg_send, sel, sel_impl};
use softbuffer::{Context, Surface};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
/// メニューバーの高さ。枠なしの窓でも macOS がこの下へ押し下げる
const MENU: f64 = 30.0;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS, WindowAttributesExtMacOS};
use winit::window::{Window, WindowId};

#[repr(C)]
#[derive(Clone, Copy)]
struct CgRect { x: f64, y: f64, w: f64, h: f64 }

/// (名前, 左上 x, 左上 y, 幅, 高さ)。原点は主ディスプレイの左上
pub fn screens() -> Vec<(String, f64, f64, f64, f64)> {
    let mut v = Vec::new();
    unsafe {
        let list: *mut Object = msg_send![class!(NSScreen), screens];
        let n: usize = msg_send![list, count];
        let mut top = 0.0;
        for i in 0..n {
            let s: *mut Object = msg_send![list, objectAtIndex: i];
            let f: CgRect = msg_send![s, frame];
            if i == 0 { top = f.h; }
            let name: *mut Object = msg_send![s, localizedName];
            let c: *const std::ffi::c_char = msg_send![name, UTF8String];
            v.push((std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned(), f.x, top - f.y - f.h, f.w, f.h));
        }
    }
    v
}

struct Win {
    app: App,
    pos: (f64, f64),
    size: (f64, f64),
    pause: Arc<AtomicBool>,
    t0: Instant,
    end: Option<Duration>,
    next: Instant,
    win: Option<(Rc<Window>, Surface<Rc<Window>, Rc<Window>>)>,
    canvas: Vec<u32>,
    mouse: (f64, f64),
    drag: bool,
    drawn: u64,
}

impl ApplicationHandler for Win {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_some() { return; }
        let attr = Window::default_attributes().with_title("スタックちゃん シミュレーター").with_decorations(false).with_active(false)
            .with_has_shadow(false).with_accepts_first_mouse(true)
            .with_position(LogicalPosition::new(self.pos.0, self.pos.1)).with_inner_size(LogicalSize::new(self.size.0, self.size.1));
        let w = Rc::new(el.create_window(attr).expect("窓を作れません"));
        let ctx = Context::new(w.clone()).expect("softbuffer");
        let s = Surface::new(&ctx, w.clone()).expect("softbuffer");
        self.win = Some((w, s));
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.end.is_some_and(|e| self.t0.elapsed() > e) { el.exit(); return; }
        let now = Instant::now();
        if now >= self.next {
            self.next = (self.next + Duration::from_micros(16_667)).max(now);
            if let Some((w, _)) = &self.win { w.request_redraw(); }
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next));
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                self.app.step(self.t0.elapsed().as_secs_f64() * 1000.0);
                self.app.compose(&mut self.canvas);
                let (w, s) = self.win.as_mut().unwrap();
                let PhysicalSize { width, height } = w.inner_size();
                let (Some(nw), Some(nh)) = (NonZeroU32::new(width), NonZeroU32::new(height)) else { return };
                s.resize(nw, nh).expect("resize");
                let mut b = s.buffer_mut().expect("buffer");
                if (width as i32, height as i32) == (WIN_W, WIN_H) {
                    b.copy_from_slice(&self.canvas);
                } else {
                    for y in 0..height as usize {
                        let sy = y * WIN_H as usize / height as usize * WIN_W as usize;
                        for x in 0..width as usize { b[y * width as usize + x] = self.canvas[sy + x * WIN_W as usize / width as usize]; }
                    }
                }
                b.present().expect("present");
                self.drawn += 1;
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => self.drag = state == ElementState::Pressed,
            WindowEvent::CursorMoved { position: p, .. } => {
                if self.drag {
                    self.app.cam.0 -= (p.x - self.mouse.0) as f32 * 0.006;
                    self.app.cam.1 = (self.app.cam.1 + (p.y - self.mouse.1) as f32 * 0.005).clamp(-0.05, 1.3);
                }
                self.mouse = (p.x, p.y);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let a = &mut self.app;
                let mut head = |dy: f64, dp: f64| {
                    a.auto_head = false;
                    let (y, p) = (a.yaw.target() + dy, a.pitch.target() + dp);
                    a.yaw.move_to(y, 500.0); a.pitch.move_to(p, 500.0);
                };
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::Escape) => el.exit(),
                    Key::Named(NamedKey::ArrowLeft) => head(-100.0, 0.0),
                    Key::Named(NamedKey::ArrowRight) => head(100.0, 0.0),
                    Key::Named(NamedKey::ArrowUp) => head(0.0, 60.0),
                    Key::Named(NamedKey::ArrowDown) => head(0.0, -60.0),
                    Key::Named(NamedKey::Space) => a.talking = !a.talking,
                    Key::Character(c) => match c {
                        "d" | "D" => a.overlay = !a.overlay,
                        "r" | "R" => a.auto_head = !a.auto_head,
                        "e" | "E" => a.emotion = match a.emotion { None => Some(0), Some(5) => None, Some(i) => Some(i + 1) },
                        "c" | "C" => { a.ring = !a.ring; self.pause.store(a.ring, Ordering::Relaxed); }
                        "m" | "M" => a.mood = match a.mood { None => Some(Mood::Listen), Some(Mood::Listen) => Some(Mood::Think), Some(Mood::Think) => Some(Mood::Done), Some(Mood::Done) => Some(Mood::Cancel), Some(Mood::Cancel) => None },
                        "l" | "L" => { self.pause.fetch_xor(true, Ordering::Relaxed); }
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

pub fn run(app: App, display: &str, pause: Arc<AtomicBool>, seconds: Option<u64>) -> Result<(), String> {
    let all = screens();
    let s = all.iter().find(|s| s.0 == display).unwrap_or_else(|| {
        eprintln!("ディスプレイ「{display}」が見つからないので「{}」に出します", all[0].0);
        &all[0]
    });
    // 上半分に、縦横比を保って収める
    let k = (s.3 / WIN_W as f64).min((s.4 / 2.0 - MENU) / WIN_H as f64);
    let size = (WIN_W as f64 * k, WIN_H as f64 * k);
    println!("表示先 {} 位置 ({}, {}) 大きさ {}x{}", s.0, s.1, s.2 + MENU, size.0, size.1);
    let el = EventLoop::builder().with_activation_policy(ActivationPolicy::Accessory)
        .with_activate_ignoring_other_apps(false).build().map_err(|e| e.to_string())?;
    let mut w = Win { app, pos: (s.1, s.2 + MENU), size, pause, t0: Instant::now(), end: seconds.map(Duration::from_secs), next: Instant::now(),
                      win: None, canvas: vec![0; (WIN_W * WIN_H) as usize], mouse: (0.0, 0.0), drag: false, drawn: 0 };
    el.run_app(&mut w).map_err(|e| e.to_string())?;
    println!("描画 {:.1} 回/秒", w.drawn as f64 / w.t0.elapsed().as_secs_f64());
    Ok(())
}

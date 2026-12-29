//! Metal。本体の立体表示と、画質を比べるための正解画像を作る。
use metal::*;
use objc::rc::autoreleasepool;
use stackchan_core::glass::GlassShape;
use stackchan_core::{H, PAD, SCENE_LEN, STRIDE, W};
use std::ffi::c_void;

#[repr(C, align(8))]
struct RefU { center: [f32; 2], r_out: f32, r_in: f32, refract: f32, stride: i32, pad: i32, w: i32 }

#[repr(C)]
pub struct ViewU { pub yaw: f32, pub pitch: f32, pub cam_yaw: f32, pub cam_pitch: f32, pub w: u32, pub h: u32 }

pub struct Gpu {
    queue: CommandQueue,
    reference: ComputePipelineState,
    robot: ComputePipelineState,
    scene: Buffer,
    ref_out: Buffer,
    lcd: Buffer,
    view: Buffer,
    vw: u32,
    vh: u32,
}

impl Gpu {
    pub fn new(vw: u32, vh: u32) -> Result<Self, String> {
        let dev = Device::system_default().ok_or("Metal が使えません")?;
        let lib = dev.new_library_with_source(include_str!("../shaders/view.metal"), &CompileOptions::new())?;
        let pipe = |n: &str| -> Result<ComputePipelineState, String> {
            let f = lib.get_function(n, None)?;
            dev.new_compute_pipeline_state_with_function(&f)
        };
        let buf = |n: usize| dev.new_buffer(n as u64, MTLResourceOptions::StorageModeShared);
        Ok(Self {
            queue: dev.new_command_queue(), reference: pipe("reference")?, robot: pipe("robot")?,
            scene: buf(SCENE_LEN * 2), ref_out: buf((W * H) as usize * 16), lcd: buf((W * H) as usize * 4),
            view: buf((vw * vh) as usize * 4), vw, vh,
        })
    }

    fn dispatch<U>(&self, p: &ComputePipelineState, a: &Buffer, b: &Buffer, u: &U, w: u64, h: u64) {
        autoreleasepool(|| {
            let cb = self.queue.new_command_buffer();
            let e = cb.new_compute_command_encoder();
            e.set_compute_pipeline_state(p);
            e.set_buffer(0, Some(a), 0);
            e.set_buffer(1, Some(b), 0);
            e.set_bytes(2, size_of::<U>() as u64, u as *const U as *const c_void);
            let tw = p.thread_execution_width();
            let th = p.max_total_threads_per_threadgroup() / tw;
            e.dispatch_threads(MTLSize::new(w, h, 1), MTLSize::new(tw, th, 1));
            e.end_encoding();
            cb.commit();
            cb.wait_until_completed();
        });
    }

    /// ガラスの部分だけの PSNR(dB)。実機の絵が、丸めない計算とどれだけ近いか
    pub fn psnr(&self, scene: &[u16], lcd: &[u16], shape: &GlassShape, c: (i32, i32)) -> f64 {
        assert_eq!(scene.len(), SCENE_LEN);
        unsafe { std::ptr::copy_nonoverlapping(scene.as_ptr(), self.scene.contents() as *mut u16, SCENE_LEN) };
        let u = RefU { center: [c.0 as f32, c.1 as f32], r_out: shape.r_out as f32, r_in: shape.r_in as f32,
                       refract: shape.refract, stride: STRIDE, pad: PAD, w: W };
        self.dispatch(&self.reference, &self.scene, &self.ref_out, &u, W as u64, H as u64);
        let r = unsafe { std::slice::from_raw_parts(self.ref_out.contents() as *const [f32; 4], (W * H) as usize) };
        let (mut e, mut n) = (0.0f64, 0u64);
        for (a, &b) in r.iter().zip(lcd) {
            if a[3] < 0.5 { continue; }
            let q = [(b >> 11) as f32 / 31.0, ((b >> 5) & 63) as f32 / 63.0, (b & 31) as f32 / 31.0];
            for i in 0..3 { e += ((a[i] - q[i]) as f64).powi(2); }
            n += 3;
        }
        10.0 * (n as f64 / e.max(1e-12)).log10()
    }

    /// 本体の立体表示。戻り値は 0x00RRGGBB
    pub fn robot(&self, lcd: &[u32], yaw: f32, pitch: f32, cam: (f32, f32)) -> &[u32] {
        assert_eq!(lcd.len(), (W * H) as usize);
        unsafe { std::ptr::copy_nonoverlapping(lcd.as_ptr(), self.lcd.contents() as *mut u32, lcd.len()) };
        let u = ViewU { yaw, pitch, cam_yaw: cam.0, cam_pitch: cam.1, w: self.vw, h: self.vh };
        self.dispatch(&self.robot, &self.lcd, &self.view, &u, self.vw as u64, self.vh as u64);
        unsafe { std::slice::from_raw_parts(self.view.contents() as *const u32, (self.vw * self.vh) as usize) }
    }
}

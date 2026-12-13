//! Safe Rust wrapper around `libov_auth_shim.a` (OpenVINO 2026 Intel NPU):
//!   1. `w600k_r50.onnx`     -> ResNet50 ArcFace 512D embedding (~9.9 ms on NPU)
//!   2. `2d106det.onnx`      -> Attention-Aware Eye Aspect Ratio (EAR) + Head Yaw (~1.4 ms on NPU)
//!   3. `minifasnet_v2.onnx` -> Silent-Face-Anti-Spoofing RGB Liveness (~1.1 ms on NPU)

use std::ffi::{CString, c_char, c_int};
use std::fs;

use crate::scrfd_arcface::EMBEDDING_DIM;

const LMK_SIZE: usize = 192;
const FAS_SIZE: usize = 80;

#[repr(C)]
struct OvAuthEngineRaw {
    _private: [u8; 0],
}

#[repr(C)]
struct OvNpuRunnerRaw {
    _private: [u8; 0],
}

#[link(name = "ov_auth_shim", kind = "static")]
#[link(name = "openvino_c")]
unsafe extern "C" {
    fn ov_auth_create(
        rec_path: *const c_char,
        lmk_path: *const c_char,
        fas_path: *const c_char,
        cache_dir: *const c_char,
    ) -> *mut OvAuthEngineRaw;
    fn ov_auth_is_npu(e: *const OvAuthEngineRaw) -> c_int;
    fn ov_auth_run_rec(e: *mut OvAuthEngineRaw, in_nchw: *mut f32, out_512: *mut f32) -> c_int;
    fn ov_auth_run_lmk(e: *mut OvAuthEngineRaw, in_nchw: *mut f32, out_212: *mut f32) -> c_int;
    fn ov_auth_run_fas(e: *mut OvAuthEngineRaw, in_nchw: *mut f32, out_3: *mut f32) -> c_int;
    fn ov_auth_destroy(e: *mut OvAuthEngineRaw);

    fn ov_npu_runner_create(
        model_path: *const c_char,
        input_shape: *const i64,
        input_rank: usize,
        cache_dir: *const c_char,
    ) -> *mut OvNpuRunnerRaw;
    fn ov_npu_runner_num_outputs(r: *const OvNpuRunnerRaw) -> usize;
    fn ov_npu_runner_run_f32(
        r: *mut OvNpuRunnerRaw,
        input_data: *const f32,
        input_shape: *const i64,
        input_rank: usize,
        out_ptrs: *mut *mut f32,
        out_caps: *const usize,
        out_lens: *mut usize,
        max_outputs: usize,
    ) -> c_int;
    fn ov_npu_runner_destroy(r: *mut OvNpuRunnerRaw);
}

pub struct AttentionResult {
    pub passed: bool,
    pub ear: f32,
    pub yaw: f32,
}

pub struct LivenessResult {
    pub passed: bool,
    pub prob_real: f32,
}

pub struct NpuAuthEngine {
    raw: *mut OvAuthEngineRaw,
    pub is_npu: bool,
    lmk_in: Vec<f32>,
    fas_in: Vec<f32>,
}

unsafe impl Send for NpuAuthEngine {}

impl NpuAuthEngine {
    pub fn load(
        rec_path: &str,
        lmk_path: &str,
        fas_path: &str,
        cache_dir: &str,
    ) -> Result<Self, String> {
        let _ = fs::create_dir_all(cache_dir);
        let c_rec = CString::new(rec_path).map_err(|_| "bad rec_path")?;
        let c_lmk = CString::new(lmk_path).map_err(|_| "bad lmk_path")?;
        let c_fas = CString::new(fas_path).map_err(|_| "bad fas_path")?;
        let c_cache = CString::new(cache_dir).map_err(|_| "bad cache_dir")?;

        let raw = unsafe {
            ov_auth_create(
                c_rec.as_ptr(),
                c_lmk.as_ptr(),
                c_fas.as_ptr(),
                c_cache.as_ptr(),
            )
        };
        if raw.is_null() {
            return Err("OpenVINO NPU auth engine init failed".to_string());
        }
        let is_npu = unsafe { ov_auth_is_npu(raw) } != 0;
        Ok(Self {
            raw,
            is_npu,
            lmk_in: vec![0.0f32; 3 * LMK_SIZE * LMK_SIZE],
            fas_in: vec![0.0f32; 3 * FAS_SIZE * FAS_SIZE],
        })
    }

    /// Encode aligned 112x112 RGB NCHW `(v - 127.5) / 127.5` via ResNet50 ArcFace on Intel NPU.
    pub fn encode_r50(&mut self, aligned_nchw: &mut [f32]) -> Result<[f32; EMBEDDING_DIM], String> {
        let mut emb = [0.0f32; EMBEDDING_DIM];
        let rc = unsafe { ov_auth_run_rec(self.raw, aligned_nchw.as_mut_ptr(), emb.as_mut_ptr()) };
        if rc != 0 {
            return Err(format!("NPU ResNet50 infer failed (rc={rc})"));
        }
        let mut norm_sq = 0.0f64;
        for &v in &emb {
            if !v.is_finite() {
                return Err("non-finite ResNet50 output".to_string());
            }
            norm_sq += (v as f64) * (v as f64);
        }
        let norm = norm_sq.sqrt();
        if norm < 1e-6 {
            return Err("zero-norm ResNet50 embedding".to_string());
        }
        for v in &mut emb {
            *v = (*v as f64 / norm) as f32;
        }
        Ok(emb)
    }

    /// Attention-Aware check (Apple Face ID style):
    /// Requires OPEN eyes (EAR >= 0.14) AND frontal screen gaze (yaw <= 0.36).
    /// Blocks unlocking while sleeping, eyes closed, or looking away!
    pub fn check_attention(
        &mut self,
        rgb: &[u8],
        w: usize,
        h: usize,
        bbox: [f32; 4],
        kps5: &[(f32, f32); 5],
    ) -> Result<AttentionResult, String> {
        let bw = (bbox[2] - bbox[0]).max(1.0);
        let bh = (bbox[3] - bbox[1]).max(1.0);
        let cx = (bbox[0] + bbox[2]) * 0.5;
        let cy = (bbox[1] + bbox[3]) * 0.5;
        let side = bw.max(bh) * 1.5;

        // Crop 1.5x square around face -> 192x192 RGB [0..255] NCHW for 2d106det.onnx
        let plane = LMK_SIZE * LMK_SIZE;
        let x0 = cx - side * 0.5;
        let y0 = cy - side * 0.5;
        let step = side / LMK_SIZE as f32;

        for dy in 0..LMK_SIZE {
            let sy = ((y0 + (dy as f32 + 0.5) * step).round() as isize).clamp(0, (h - 1) as isize) as usize;
            let srow = sy * w * 3;
            let drow = dy * LMK_SIZE;
            for dx in 0..LMK_SIZE {
                let sx = ((x0 + (dx as f32 + 0.5) * step).round() as isize).clamp(0, (w - 1) as isize) as usize;
                let si = srow + sx * 3;
                let di = drow + dx;
                self.lmk_in[di] = rgb[si] as f32;
                self.lmk_in[plane + di] = rgb[si + 1] as f32;
                self.lmk_in[2 * plane + di] = rgb[si + 2] as f32;
            }
        }

        let mut pts = [0.0f32; 212];
        let rc = unsafe { ov_auth_run_lmk(self.raw, self.lmk_in.as_mut_ptr(), pts.as_mut_ptr()) };
        if rc != 0 {
            return Err(format!("NPU 2d106det infer failed (rc={rc})"));
        }

        let pt = |idx: usize| -> (f32, f32) { (pts[idx * 2], pts[idx * 2 + 1]) };
        let dist = |a: (f32, f32), b: (f32, f32)| -> f32 {
            ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
        };

        // InsightFace 106-point eye contours:
        // Right eye (viewer's left): corners 35 & 39; upper/lower lids (36,40), (37,41), (38,42) — wait:
        // In 2d106det: right eye = 33..42 (corners 35, 39; vertical pairs 36-40, 37-41),
        // left eye = 87..96 (corners 89, 93; vertical pairs 90-94, 91-95).
        let ear_eye = |c1: usize, c2: usize, u1: usize, d1: usize, u2: usize, d2: usize| -> f32 {
            let horiz = dist(pt(c1), pt(c2)).max(1e-4);
            let vert = 0.5 * (dist(pt(u1), pt(d1)) + dist(pt(u2), pt(d2)));
            vert / horiz
        };

        let ear_r = ear_eye(35, 39, 36, 40, 37, 41);
        let ear_l = ear_eye(89, 93, 90, 94, 91, 95);
        let ear = 0.5 * (ear_r + ear_l);

        // Frontal attention yaw from 5-point SCRFD keypoints (eyes + nose)
        let eye_mid_x = 0.5 * (kps5[0].0 + kps5[1].0);
        let eye_dist = ((kps5[1].0 - kps5[0].0).powi(2) + (kps5[1].1 - kps5[0].1).powi(2))
            .sqrt()
            .max(1.0);
        let yaw = ((kps5[2].0 - eye_mid_x) / eye_dist).abs();

        // Open eyes (measured ~0.47-0.52 open vs ~0.10-0.18 closed) + facing screen
        let passed = ear >= 0.22 && yaw <= 0.36;
        Ok(AttentionResult { passed, ear, yaw })
    }

    /// Silent-Face-Anti-Spoofing MiniFASNetV2 (2.7x 80x80 BGR [0..255]) on Intel NPU.
    /// Class 1 = Real Live Face; Class 0/2 = Paper/Screen/Mask Spoof.
    pub fn check_liveness_rgb(
        &mut self,
        rgb: &[u8],
        w: usize,
        h: usize,
        bbox: [f32; 4],
    ) -> Result<LivenessResult, String> {
        let bw = (bbox[2] - bbox[0]).max(1.0);
        let bh = (bbox[3] - bbox[1]).max(1.0);
        let cx = (bbox[0] + bbox[2]) * 0.5;
        let cy = (bbox[1] + bbox[3]) * 0.5;
        let scale = 2.7f32.min((w as f32 - 1.0) / bw).min((h as f32 - 1.0) / bh);
        let crop_w = bw * scale;
        let crop_h = bh * scale;
        let x0 = cx - crop_w * 0.5;
        let y0 = cy - crop_h * 0.5;

        let plane = FAS_SIZE * FAS_SIZE;
        let step_x = crop_w / FAS_SIZE as f32;
        let step_y = crop_h / FAS_SIZE as f32;

        // MiniFASNetV2 expects BGR [0..255] NCHW
        for dy in 0..FAS_SIZE {
            let sy = ((y0 + (dy as f32 + 0.5) * step_y).round() as isize).clamp(0, (h - 1) as isize) as usize;
            let srow = sy * w * 3;
            let drow = dy * FAS_SIZE;
            for dx in 0..FAS_SIZE {
                let sx = ((x0 + (dx as f32 + 0.5) * step_x).round() as isize).clamp(0, (w - 1) as isize) as usize;
                let si = srow + sx * 3;
                let di = drow + dx;
                self.fas_in[di] = rgb[si + 2] as f32;             // B
                self.fas_in[plane + di] = rgb[si + 1] as f32;     // G
                self.fas_in[2 * plane + di] = rgb[si] as f32;     // R
            }
        }

        let mut logits = [0.0f32; 3];
        let rc = unsafe { ov_auth_run_fas(self.raw, self.fas_in.as_mut_ptr(), logits.as_mut_ptr()) };
        if rc != 0 {
            return Err(format!("NPU MiniFASNetV2 infer failed (rc={rc})"));
        }

        let max_l = logits[0].max(logits[1]).max(logits[2]);
        let e0 = (logits[0] - max_l).exp();
        let e1 = (logits[1] - max_l).exp();
        let e2 = (logits[2] - max_l).exp();
        let prob_real = e1 / (e0 + e1 + e2);

        Ok(LivenessResult {
            passed: prob_real >= 0.45,
            prob_real,
        })
    }
}

impl Drop for NpuAuthEngine {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { ov_auth_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Multi-output Intel NPU session over OpenVINO C API (used for SCRFD & MobileFaceNet).
pub struct OvNpuSession {
    raw: *mut OvNpuRunnerRaw,
    num_outputs: usize,
}

unsafe impl Send for OvNpuSession {}

impl OvNpuSession {
    pub fn load(path: &str, static_shape: &[i64], cache_dir: &str) -> Result<Self, String> {
        if !cache_dir.is_empty() {
            let _ = fs::create_dir_all(cache_dir);
        }
        let cpath = CString::new(path).map_err(|_| "invalid model path")?;
        let ccache = CString::new(cache_dir).map_err(|_| "invalid cache_dir")?;
        let raw = unsafe {
            ov_npu_runner_create(
                cpath.as_ptr(),
                static_shape.as_ptr(),
                static_shape.len(),
                ccache.as_ptr(),
            )
        };
        if raw.is_null() {
            return Err(format!("OpenVINO NPU load failed for {path}"));
        }
        let num_outputs = unsafe { ov_npu_runner_num_outputs(raw) };
        Ok(Self { raw, num_outputs })
    }

    pub fn num_outputs(&self) -> usize {
        self.num_outputs
    }

    pub fn run_f32(
        &mut self,
        input: &[f32],
        shape: &[i64],
        out_bufs: &mut [Vec<f32>],
    ) -> Result<Vec<usize>, String> {
        if out_bufs.len() < self.num_outputs {
            return Err("output buffer slice too small".to_string());
        }
        let mut ptrs: Vec<*mut f32> = out_bufs.iter_mut().map(|v| v.as_mut_ptr()).collect();
        let caps: Vec<usize> = out_bufs.iter().map(|v| v.len()).collect();
        let mut lens = vec![0usize; self.num_outputs];

        let rc = unsafe {
            ov_npu_runner_run_f32(
                self.raw,
                input.as_ptr(),
                shape.as_ptr(),
                shape.len(),
                ptrs.as_mut_ptr(),
                caps.as_ptr(),
                lens.as_mut_ptr(),
                self.num_outputs,
            )
        };
        if rc != 0 {
            return Err(format!("OpenVINO NPU inference failed (rc={rc})"));
        }
        Ok(lens)
    }
}

impl Drop for OvNpuSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { ov_npu_runner_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

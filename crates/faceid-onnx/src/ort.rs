//! Safe Rust wrapper around `libort_shim.a` + system `libonnxruntime.so`.

use std::ffi::{CString, c_char, c_int};

#[repr(C)]
struct OrtRunnerRaw {
    _private: [u8; 0],
}

#[link(name = "ort_shim", kind = "static")]
#[link(name = "onnxruntime")]
unsafe extern "C" {
    fn ort_runner_create(model_path: *const c_char, intra_threads: c_int) -> *mut OrtRunnerRaw;
    fn ort_runner_destroy(r: *mut OrtRunnerRaw);
    fn ort_runner_num_outputs(r: *const OrtRunnerRaw) -> usize;
    fn ort_runner_run_f32(
        r: *mut OrtRunnerRaw,
        input_data: *const f32,
        input_shape: *const i64,
        input_rank: usize,
        input_elems: usize,
        out_ptrs: *mut *mut f32,
        out_caps: *const usize,
        out_lens: *mut usize,
        max_outputs: usize,
    ) -> c_int;
}

pub struct OrtSession {
    raw: *mut OrtRunnerRaw,
    num_outputs: usize,
}

unsafe impl Send for OrtSession {}

impl OrtSession {
    pub fn load(path: &str, intra_threads: i32) -> Result<Self, String> {
        let cpath = CString::new(path).map_err(|_| "invalid model path")?;
        let raw = unsafe { ort_runner_create(cpath.as_ptr(), intra_threads as c_int) };
        if raw.is_null() {
            return Err(format!("failed to load ONNX model: {path}"));
        }
        let num_outputs = unsafe { ort_runner_num_outputs(raw) };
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
            ort_runner_run_f32(
                self.raw,
                input.as_ptr(),
                shape.as_ptr(),
                shape.len(),
                input.len(),
                ptrs.as_mut_ptr(),
                caps.as_ptr(),
                lens.as_mut_ptr(),
                self.num_outputs,
            )
        };
        if rc != 0 {
            return Err(format!("ONNX inference failed (rc={rc})"));
        }
        Ok(lens)
    }
}

impl Drop for OrtSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { ort_runner_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

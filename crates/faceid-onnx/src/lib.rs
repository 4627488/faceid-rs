//! ONNX Runtime SCRFD + ArcFace 512D + optional OpenVINO Intel NPU engine
//! (ResNet50 ArcFace + 2d106det Attention-Aware + MiniFASNetV2 Liveness).

#[cfg(has_openvino_npu)]
pub mod npu_auth;
pub mod ort;
pub mod scrfd_arcface;

#[cfg(not(has_openvino_npu))]
pub mod npu_auth {
    use crate::scrfd_arcface::EMBEDDING_DIM;

    #[derive(Debug, Clone, Copy)]
    pub struct AttentionResult {
        pub passed: bool,
        pub ear: f32,
        pub yaw: f32,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct LivenessResult {
        pub passed: bool,
        pub prob_real: f32,
    }

    pub struct NpuAuthEngine {
        pub is_npu: bool,
    }

    impl NpuAuthEngine {
        pub fn load(
            _r50_path: &str,
            _lmk106_path: &str,
            _liveness_path: &str,
            _cache_dir: &str,
        ) -> Result<Self, String> {
            Err("OpenVINO NPU support was not compiled in".to_string())
        }

        pub fn encode_r50(&mut self, _aligned_nchw: &mut [f32]) -> Result<[f32; EMBEDDING_DIM], String> {
            Err("OpenVINO NPU not available".to_string())
        }

        pub fn check_attention(
            &mut self,
            _rgb: &[u8],
            _w: usize,
            _h: usize,
            _bbox: [f32; 4],
            _kps5: &[(f32, f32); 5],
        ) -> Result<AttentionResult, String> {
            Err("OpenVINO NPU not available".to_string())
        }

        pub fn check_liveness_rgb(
            &mut self,
            _rgb: &[u8],
            _w: usize,
            _h: usize,
            _bbox: [f32; 4],
        ) -> Result<LivenessResult, String> {
            Err("OpenVINO NPU not available".to_string())
        }
    }

    pub struct OvNpuSession;

    impl OvNpuSession {
        pub fn load(_path: &str, _static_shape: &[i64], _cache_dir: &str) -> Result<Self, String> {
            Err("OpenVINO NPU support was not compiled in".to_string())
        }

        pub fn num_outputs(&self) -> usize {
            0
        }

        pub fn run_f32(
            &mut self,
            _input: &[f32],
            _shape: &[i64],
            _out_bufs: &mut [Vec<f32>],
        ) -> Result<Vec<usize>, String> {
            Err("OpenVINO NPU not available".to_string())
        }
    }
}

pub use npu_auth::{AttentionResult, LivenessResult, NpuAuthEngine, OvNpuSession};
pub use scrfd_arcface::{EMBEDDING_DIM, FaceDetection, FacePipeline, FaceResult};

pub fn has_compiled_npu_support() -> bool {
    cfg!(has_openvino_npu)
}

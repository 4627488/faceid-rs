//! ONNX Runtime SCRFD face detector + 5-point Umeyama alignment + ArcFace 512D encoder.

pub mod ort;
pub mod scrfd_arcface;

pub use scrfd_arcface::{EMBEDDING_DIM, FacePipeline, FaceResult};

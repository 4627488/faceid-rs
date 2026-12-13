//! Pure-Rust InsightFace SCRFD (`det_500m.onnx`) + 5-point Umeyama similarity alignment
//! + ArcFace WebFace600K (`w600k_mbf.onnx`, 512D L2-normalized cosine embeddings).

use crate::npu_auth::OvNpuSession;
use crate::ort::OrtSession;

pub const EMBEDDING_DIM: usize = 512;
const DET_SIZE: usize = 640;
const REC_SIZE: usize = 112;

enum InferenceSession {
    Ort(OrtSession),
    OvNpu(OvNpuSession),
}

impl InferenceSession {
    fn load(path: &str, static_shape: &[i64], use_npu: bool, cache_dir: &str) -> Result<Self, String> {
        if use_npu && crate::has_compiled_npu_support() {
            if let Ok(ov) = OvNpuSession::load(path, static_shape, cache_dir) {
                return Ok(Self::OvNpu(ov));
            }
        }
        Ok(Self::Ort(OrtSession::load(path, 2)?))
    }

    fn is_npu(&self) -> bool {
        matches!(self, Self::OvNpu(_))
    }

    fn num_outputs(&self) -> usize {
        match self {
            Self::Ort(s) => s.num_outputs(),
            Self::OvNpu(s) => s.num_outputs(),
        }
    }

    fn run_f32(
        &mut self,
        input: &[f32],
        shape: &[i64],
        out_bufs: &mut [Vec<f32>],
    ) -> Result<Vec<usize>, String> {
        match self {
            Self::Ort(s) => s.run_f32(input, shape, out_bufs),
            Self::OvNpu(s) => s.run_f32(input, shape, out_bufs),
        }
    }
}

/// InsightFace official 5-point reference landmarks on a 112x112 aligned crop.
const ARCFACE_DST: [(f64, f64); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

#[derive(Clone, Debug)]
pub struct FaceDetection {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub score: f32,
    pub kps: [(f32, f32); 5],
}

#[derive(Clone, Debug)]
pub struct FaceResult {
    pub det: FaceDetection,
    pub center_norm: (f64, f64),
    pub embedding: [f32; EMBEDDING_DIM],
}

pub struct FacePipeline {
    det_sess: InferenceSession,
    rec_sess: Option<InferenceSession>,
    det_input: Vec<f32>,
    det_outputs: Vec<Vec<f32>>,
    rec_input: Vec<f32>,
    rec_outputs: Vec<Vec<f32>>,
}

impl FacePipeline {
    pub fn load(det_path: &str, rec_path: &str) -> Result<Self, String> {
        Self::load_with_npu(det_path, Some(rec_path), false, "")
    }

    /// Load SCRFD face detector (and optional baseline ArcFace recognizer), automatically
    /// offloading to Intel NPU via OpenVINO when `use_npu` is enabled and falling back to
    /// ONNX Runtime CPU otherwise.
    pub fn load_with_npu(
        det_path: &str,
        rec_path: Option<&str>,
        use_npu: bool,
        cache_dir: &str,
    ) -> Result<Self, String> {
        let det_shape = [1i64, 3, DET_SIZE as i64, DET_SIZE as i64];
        let rec_shape = [1i64, 3, REC_SIZE as i64, REC_SIZE as i64];
        let det_sess = InferenceSession::load(det_path, &det_shape, use_npu, cache_dir)?;
        if det_sess.num_outputs() != 9 {
            return Err(format!(
                "expected 9 outputs from SCRFD detector, got {}",
                det_sess.num_outputs()
            ));
        }
        let rec_sess = match rec_path {
            Some(p) => Some(InferenceSession::load(p, &rec_shape, use_npu, cache_dir)?),
            None => None,
        };
        // Pre-allocate output buffers generously for 640x640 SCRFD (max 128000 floats for stride-8 kps)
        let det_outputs = vec![
            vec![0.0f32; 16384],
            vec![0.0f32; 4096],
            vec![0.0f32; 1024],
            vec![0.0f32; 65536],
            vec![0.0f32; 16384],
            vec![0.0f32; 4096],
            vec![0.0f32; 131072],
            vec![0.0f32; 32768],
            vec![0.0f32; 8192],
        ];
        let rec_outputs = vec![vec![0.0f32; EMBEDDING_DIM]];

        Ok(Self {
            det_sess,
            rec_sess,
            det_input: vec![0.0f32; 3 * DET_SIZE * DET_SIZE],
            det_outputs,
            rec_input: vec![0.0f32; 3 * REC_SIZE * REC_SIZE],
            rec_outputs,
        })
    }

    pub fn det_is_npu(&self) -> bool {
        self.det_sess.is_npu()
    }

    pub fn rec_is_npu(&self) -> bool {
        self.rec_sess.as_ref().is_some_and(InferenceSession::is_npu)
    }

    /// Detect single valid face and return Umeyama-aligned 112x112 NCHW float buffer for NPU ResNet50.
    pub fn detect_and_align_nchw(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        min_score: f32,
    ) -> Result<Option<(FaceDetection, (f64, f64), Vec<f32>)>, String> {
        let dets = self.detect_faces(rgb, width, height, min_score)?;
        if dets.len() != 1 {
            return Ok(None);
        }
        let det = dets[0].clone();
        let eye_dx = det.kps[1].0 - det.kps[0].0;
        let eye_dy = det.kps[1].1 - det.kps[0].1;
        let eye_span = (eye_dx * eye_dx + eye_dy * eye_dy).sqrt();
        if eye_span < 24.0 {
            return Ok(None);
        }
        self.fill_aligned_nchw(rgb, width, height, &det.kps);
        let cx = ((det.x1 + det.x2) * 0.5) as f64 / (width.max(1) as f64);
        let cy = ((det.y1 + det.y2) * 0.5) as f64 / (height.max(1) as f64);
        Ok(Some((det, (cx, cy), self.rec_input.clone())))
    }

    fn fill_aligned_nchw(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        kps: &[(f32, f32); 5],
    ) {
        let mut dst = [(0.0f64, 0.0f64); 5];
        for i in 0..5 {
            dst[i] = (kps[i].0 as f64, kps[i].1 as f64);
        }
        let (a, b, tx, ty) = fit_similarity_2d(&ARCFACE_DST, &dst);
        let plane = REC_SIZE * REC_SIZE;
        let max_x = (width - 1) as f64;
        let max_y = (height - 1) as f64;

        for y in 0..REC_SIZE {
            let yf = y as f64;
            for x in 0..REC_SIZE {
                let xf = x as f64;
                let sx = (a * xf - b * yf + tx).clamp(0.0, max_x - 1.001);
                let sy = (b * xf + a * yf + ty).clamp(0.0, max_y - 1.001);
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let wx = (sx - x0 as f64) as f32;
                let wy = (sy - y0 as f64) as f32;
                let wx0 = 1.0 - wx;
                let wy0 = 1.0 - wy;

                let i00 = (y0 * width + x0) * 3;
                let i01 = (y0 * width + x0 + 1) * 3;
                let i10 = ((y0 + 1) * width + x0) * 3;
                let i11 = ((y0 + 1) * width + x0 + 1) * 3;

                let dst_idx = y * REC_SIZE + x;
                for c in 0..3 {
                    let v00 = rgb[i00 + c] as f32;
                    let v01 = rgb[i01 + c] as f32;
                    let v10 = rgb[i10 + c] as f32;
                    let v11 = rgb[i11 + c] as f32;
                    let val = (v00 * wx0 + v01 * wx) * wy0 + (v10 * wx0 + v11 * wx) * wy;
                    self.rec_input[c * plane + dst_idx] = (val - 127.5) / 127.5;
                }
            }
        }
    }

    /// Detect faces on an RGB u8 image (`width x height x 3`) and extract a 512D ArcFace embedding
    /// if exactly ONE valid frontal face is present.
    pub fn detect_and_encode(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        min_score: f32,
    ) -> Result<Option<FaceResult>, String> {
        let dets = self.detect_faces(rgb, width, height, min_score)?;
        if dets.len() != 1 {
            return Ok(None);
        }
        let det = &dets[0];
        let eye_dx = det.kps[1].0 - det.kps[0].0;
        let eye_dy = det.kps[1].1 - det.kps[0].1;
        let eye_span = (eye_dx * eye_dx + eye_dy * eye_dy).sqrt();
        if eye_span < 24.0 {
            return Ok(None);
        }

        let emb = self.encode_aligned(rgb, width, height, &det.kps)?;
        let cx = ((det.x1 + det.x2) * 0.5) as f64 / (width.max(1) as f64);
        let cy = ((det.y1 + det.y2) * 0.5) as f64 / (height.max(1) as f64);
        Ok(Some(FaceResult {
            det: det.clone(),
            center_norm: (cx, cy),
            embedding: emb,
        }))
    }

    fn detect_faces(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        min_score: f32,
    ) -> Result<Vec<FaceDetection>, String> {
        // Aspect-preserving letterbox resize into top-left of 640x640 buffer
        let scale = (DET_SIZE as f32 / width as f32).min(DET_SIZE as f32 / height as f32);
        let new_w = ((width as f32 * scale).round() as usize).clamp(1, DET_SIZE);
        let new_h = ((height as f32 * scale).round() as usize).clamp(1, DET_SIZE);

        self.det_input.fill(0.0);
        let plane = DET_SIZE * DET_SIZE;
        let inv_scale_x = width as f32 / new_w as f32;
        let inv_scale_y = height as f32 / new_h as f32;

        for y in 0..new_h {
            let sy = ((y as f32 + 0.5) * inv_scale_y - 0.5).clamp(0.0, (height - 1) as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(height - 1);
            let wy = sy - y0 as f32;
            let wy0 = 1.0 - wy;

            for x in 0..new_w {
                let sx = ((x as f32 + 0.5) * inv_scale_x - 0.5).clamp(0.0, (width - 1) as f32);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(width - 1);
                let wx = sx - x0 as f32;
                let wx0 = 1.0 - wx;

                let i00 = (y0 * width + x0) * 3;
                let i01 = (y0 * width + x1) * 3;
                let i10 = (y1 * width + x0) * 3;
                let i11 = (y1 * width + x1) * 3;

                let dst_idx = y * DET_SIZE + x;
                for c in 0..3 {
                    let v00 = rgb[i00 + c] as f32;
                    let v01 = rgb[i01 + c] as f32;
                    let v10 = rgb[i10 + c] as f32;
                    let v11 = rgb[i11 + c] as f32;
                    let val = (v00 * wx0 + v01 * wx) * wy0 + (v10 * wx0 + v11 * wx) * wy;
                    self.det_input[c * plane + dst_idx] = (val - 127.5) / 128.0;
                }
            }
        }

        let shape = [1i64, 3, DET_SIZE as i64, DET_SIZE as i64];
        let lens = self
            .det_sess
            .run_f32(&self.det_input, &shape, &mut self.det_outputs)?;

        let strides = [8usize, 16, 32];
        let mut proposals = Vec::new();
        for (idx, &stride) in strides.iter().enumerate() {
            let scores = &self.det_outputs[idx][..lens[idx]];
            let bboxes = &self.det_outputs[idx + 3][..lens[idx + 3]];
            let kpss = &self.det_outputs[idx + 6][..lens[idx + 6]];

            let fh = DET_SIZE / stride;
            let fw = DET_SIZE / stride;
            let expected = fh * fw * 2;
            if scores.len() < expected || bboxes.len() < expected * 4 || kpss.len() < expected * 10 {
                continue;
            }

            for i in 0..expected {
                let sc = scores[i];
                if sc < min_score {
                    continue;
                }
                let cell = i / 2;
                let cy = (cell / fw) as f32 * stride as f32;
                let cx = (cell % fw) as f32 * stride as f32;

                let b = i * 4;
                let x1 = (cx - bboxes[b] * stride as f32) / scale;
                let y1 = (cy - bboxes[b + 1] * stride as f32) / scale;
                let x2 = (cx + bboxes[b + 2] * stride as f32) / scale;
                let y2 = (cy + bboxes[b + 3] * stride as f32) / scale;

                let k = i * 10;
                let mut kps = [(0.0f32, 0.0f32); 5];
                for p in 0..5 {
                    kps[p] = (
                        (cx + kpss[k + p * 2] * stride as f32) / scale,
                        (cy + kpss[k + p * 2 + 1] * stride as f32) / scale,
                    );
                }

                proposals.push(FaceDetection {
                    x1: x1.clamp(0.0, width as f32),
                    y1: y1.clamp(0.0, height as f32),
                    x2: x2.clamp(0.0, width as f32),
                    y2: y2.clamp(0.0, height as f32),
                    score: sc,
                    kps,
                });
            }
        }

        proposals.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        Ok(nms(proposals, 0.40))
    }

    fn encode_aligned(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
        kps: &[(f32, f32); 5],
    ) -> Result<[f32; EMBEDDING_DIM], String> {
        let src: [(f64, f64); 5] = [
            (kps[0].0 as f64, kps[0].1 as f64),
            (kps[1].0 as f64, kps[1].1 as f64),
            (kps[2].0 as f64, kps[2].1 as f64),
            (kps[3].0 as f64, kps[3].1 as f64),
            (kps[4].0 as f64, kps[4].1 as f64),
        ];

        // Compute inverse 2D similarity transform: dst (112x112) -> src (original image)
        let (a, b, tx, ty) = fit_similarity_2d(&ARCFACE_DST, &src);

        let plane = REC_SIZE * REC_SIZE;
        for y in 0..REC_SIZE {
            for x in 0..REC_SIZE {
                let xf = x as f64;
                let yf = y as f64;
                let sx = a * xf - b * yf + tx;
                let sy = b * xf + a * yf + ty;

                let dst_idx = y * REC_SIZE + x;
                if sx < 0.0 || sy < 0.0 || sx >= (width - 1) as f64 || sy >= (height - 1) as f64 {
                    for c in 0..3 {
                        self.rec_input[c * plane + dst_idx] = -1.0;
                    }
                    continue;
                }
                let x0 = sx.floor() as usize;
                let y0 = sy.floor() as usize;
                let wx = (sx - x0 as f64) as f32;
                let wy = (sy - y0 as f64) as f32;
                let wx0 = 1.0 - wx;
                let wy0 = 1.0 - wy;

                let i00 = (y0 * width + x0) * 3;
                let i01 = (y0 * width + x0 + 1) * 3;
                let i10 = ((y0 + 1) * width + x0) * 3;
                let i11 = ((y0 + 1) * width + x0 + 1) * 3;

                for c in 0..3 {
                    let v00 = rgb[i00 + c] as f32;
                    let v01 = rgb[i01 + c] as f32;
                    let v10 = rgb[i10 + c] as f32;
                    let v11 = rgb[i11 + c] as f32;
                    let val = (v00 * wx0 + v01 * wx) * wy0 + (v10 * wx0 + v11 * wx) * wy;
                    self.rec_input[c * plane + dst_idx] = (val - 127.5) / 127.5;
                }
            }
        }

        let shape = [1i64, 3, REC_SIZE as i64, REC_SIZE as i64];
        let rec_sess = self
            .rec_sess
            .as_mut()
            .ok_or_else(|| "baseline recognizer session was not loaded".to_string())?;
        let lens = rec_sess.run_f32(&self.rec_input, &shape, &mut self.rec_outputs)?;
        if lens[0] != EMBEDDING_DIM {
            return Err(format!("unexpected ArcFace output dim {}", lens[0]));
        }

        let mut emb = [0.0f32; EMBEDDING_DIM];
        let mut norm_sq = 0.0f64;
        for i in 0..EMBEDDING_DIM {
            let v = self.rec_outputs[0][i];
            if !v.is_finite() {
                return Err("non-finite ArcFace output".to_string());
            }
            emb[i] = v;
            norm_sq += (v as f64) * (v as f64);
        }
        let norm = norm_sq.sqrt();
        if norm < 1e-6 {
            return Err("zero-norm ArcFace embedding".to_string());
        }
        for v in &mut emb {
            *v = (*v as f64 / norm) as f32;
        }
        Ok(emb)
    }
}

/// Closed-form 2D similarity least squares (Umeyama) mapping `from` -> `to`:
///   to_x = a * x - b * y + tx
///   to_y = b * x + a * y + ty
fn fit_similarity_2d(from: &[(f64, f64); 5], to: &[(f64, f64); 5]) -> (f64, f64, f64, f64) {
    let mut mx = 0.0;
    let mut my = 0.0;
    let mut nx = 0.0;
    let mut ny = 0.0;
    for i in 0..5 {
        mx += from[i].0;
        my += from[i].1;
        nx += to[i].0;
        ny += to[i].1;
    }
    mx /= 5.0;
    my /= 5.0;
    nx /= 5.0;
    ny /= 5.0;

    let mut denom = 0.0;
    let mut num_a = 0.0;
    let mut num_b = 0.0;
    for i in 0..5 {
        let fx = from[i].0 - mx;
        let fy = from[i].1 - my;
        let tx = to[i].0 - nx;
        let ty = to[i].1 - ny;
        denom += fx * fx + fy * fy;
        num_a += fx * tx + fy * ty;
        num_b += fx * ty - fy * tx;
    }
    let denom = denom.max(1e-9);
    let a = num_a / denom;
    let b = num_b / denom;
    let tx = nx - (a * mx - b * my);
    let ty = ny - (b * mx + a * my);
    (a, b, tx, ty)
}

fn iou(a: &FaceDetection, b: &FaceDetection) -> f32 {
    let xx1 = a.x1.max(b.x1);
    let yy1 = a.y1.max(b.y1);
    let xx2 = a.x2.min(b.x2);
    let yy2 = a.y2.min(b.y2);
    let w = (xx2 - xx1).max(0.0);
    let h = (yy2 - yy1).max(0.0);
    let inter = w * h;
    let area_a = (a.x2 - a.x1).max(0.0) * (a.y2 - a.y1).max(0.0);
    let area_b = (b.x2 - b.x1).max(0.0) * (b.y2 - b.y1).max(0.0);
    inter / (area_a + area_b - inter + 1e-6)
}

fn nms(sorted: Vec<FaceDetection>, thresh: f32) -> Vec<FaceDetection> {
    let mut kept: Vec<FaceDetection> = Vec::new();
    for cand in sorted {
        if kept.iter().all(|k| iou(k, &cand) < thresh) {
            kept.push(cand);
        }
    }
    kept
}

pub fn max_cosine_similarity(known: &[[f32; EMBEDDING_DIM]], probe: &[f32; EMBEDDING_DIM]) -> f32 {
    let mut best = -1.0f32;
    for k in known {
        let mut dot = 0.0f32;
        for i in 0..EMBEDDING_DIM {
            dot += k[i] * probe[i];
        }
        if dot > best {
            best = dot;
        }
    }
    best
}

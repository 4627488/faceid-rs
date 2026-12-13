//! Non-sensitive template metadata (`.meta.json`), unlock history (`history.jsonl`),
//! and live side-by-side RGB + IR preview frame compositing (`preview.rgb`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use faceid_core::profile::ProfileBank;
use faceid_onnx::FaceDetection;

pub const PREVIEW_W: usize = 640;
pub const PREVIEW_H: usize = 240;
pub const PREVIEW_PATH: &str = "/run/faceid-rs/preview.rgb";

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write non-sensitive display metadata (`<vault_dir>/<user>.meta.json`, mode 0644).
/// Contains ONLY timestamps and counts — ZERO BioHash bits, ZERO salt, ZERO biometric vectors.
pub fn write_user_meta(vault_dir: &str, username: &str, bank: &ProfileBank) {
    let dir = vault_dir.trim_end_matches('/');
    let _ = fs::create_dir_all(dir);
    let path = format!("{dir}/{username}.meta.json");
    let tmp = format!("{path}.tmp");

    let fmt_ts = |items: &[(u64, [u64; 8])]| -> String {
        items
            .iter()
            .map(|(ts, _)| ts.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };

    let json = format!(
        "{{\n  \"user\": \"{username}\",\n  \"updated_at\": {},\n  \"ir_anchors\": [{}],\n  \"rgb_anchors\": [{}],\n  \"ir_adaptive\": [{}],\n  \"rgb_adaptive\": [{}]\n}}\n",
        now_unix_secs(),
        fmt_ts(&bank.ir_anchor),
        fmt_ts(&bank.rgb_anchor),
        fmt_ts(&bank.ir_adaptive),
        fmt_ts(&bank.rgb_adaptive),
    );
    if fs::write(&tmp, json).is_ok() {
        let _ = std::process::Command::new("/usr/bin/chmod")
            .args(["0644", &tmp])
            .status();
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn remove_user_meta(vault_dir: &str, username: &str) {
    let path = format!("{}/{username}.meta.json", vault_dir.trim_end_matches('/'));
    let _ = fs::remove_file(path);
}

/// Append one unlock attempt record to `<vault_dir>/history.jsonl` (capped to last 200 lines).
#[allow(clippy::too_many_arguments)]
pub fn append_history(
    vault_dir: &str,
    username: &str,
    passed: bool,
    mode: &str,
    ir_sim: f32,
    rgb_sim: f32,
    ear: f32,
    liveness: f32,
    skew_ms: f64,
    learned: bool,
) {
    let dir = vault_dir.trim_end_matches('/');
    let _ = fs::create_dir_all(dir);
    let path = format!("{dir}/history.jsonl");
    let line = format!(
        "{{\"ts\":{},\"user\":\"{}\",\"ok\":{},\"mode\":\"{}\",\"ir\":{:.3},\"rgb\":{:.3},\"ear\":{:.2},\"live\":{:.2},\"skew\":{:.0},\"learned\":{}}}\n",
        now_unix_secs(),
        username,
        passed,
        mode,
        ir_sim,
        rgb_sim,
        ear,
        liveness,
        skew_ms,
        learned
    );

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
        let _ = std::process::Command::new("/usr/bin/chmod")
            .args(["0644", &path])
            .status();
    }

    // Keep file compact (max 200 entries)
    if let Ok(text) = fs::read_to_string(&path) {
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() > 220 {
            let trimmed = lines[lines.len() - 200..].join("\n") + "\n";
            let tmp = format!("{path}.tmp");
            if fs::write(&tmp, trimmed).is_ok() {
                let _ = std::process::Command::new("/usr/bin/chmod")
                    .args(["0644", &tmp])
                    .status();
                let _ = fs::rename(&tmp, &path);
            }
        }
    }
}

pub fn clear_history(vault_dir: &str) -> Result<(), String> {
    let path = format!("{}/history.jsonl", vault_dir.trim_end_matches('/'));
    if Path::new(&path).exists() {
        fs::write(&path, "").map_err(|e| format!("failed to clear history: {e}"))?;
    }
    Ok(())
}

/// Composite a 640x240 RGB24 live preview: left 320x240 = RGB camera, right 320x240 = IR camera,
/// with green face bounding box and 5 alignment keypoints drawn on each detected face.
pub fn write_preview_frame(
    rgb_frame: Option<(&[u8], usize, usize, Option<&FaceDetection>)>,
    ir_frame: Option<(&[u8], usize, usize, Option<&FaceDetection>)>,
) {
    let half_w = PREVIEW_W / 2;
    let mut canvas = vec![24u8; PREVIEW_W * PREVIEW_H * 3];

    if let Some((buf, sw, sh, det)) = rgb_frame {
        blit_scaled(&mut canvas, PREVIEW_W, 0, half_w, PREVIEW_H, buf, sw, sh);
        if let Some(d) = det {
            draw_detection(&mut canvas, PREVIEW_W, PREVIEW_H, 0, half_w, PREVIEW_H, sw, sh, d, [50, 225, 110]);
        }
    }
    if let Some((buf, sw, sh, det)) = ir_frame {
        blit_scaled(&mut canvas, PREVIEW_W, half_w, half_w, PREVIEW_H, buf, sw, sh);
        if let Some(d) = det {
            draw_detection(&mut canvas, PREVIEW_W, PREVIEW_H, half_w, half_w, PREVIEW_H, sw, sh, d, [90, 200, 255]);
        }
    }

    // Thin center divider
    for y in 0..PREVIEW_H {
        let idx = (y * PREVIEW_W + half_w) * 3;
        canvas[idx] = 60;
        canvas[idx + 1] = 64;
        canvas[idx + 2] = 72;
    }

    if let Some(parent) = Path::new(PREVIEW_PATH).parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = format!("{PREVIEW_PATH}.tmp");
    if fs::write(&tmp, &canvas).is_ok() {
        let _ = std::process::Command::new("/usr/bin/chmod")
            .args(["0644", &tmp])
            .status();
        let _ = fs::rename(&tmp, PREVIEW_PATH);
    }
}

pub fn clear_preview_frame() {
    let _ = fs::remove_file(PREVIEW_PATH);
}

#[allow(clippy::too_many_arguments)]
fn blit_scaled(
    dst: &mut [u8],
    dst_stride: usize,
    dst_x0: usize,
    dw: usize,
    dh: usize,
    src: &[u8],
    sw: usize,
    sh: usize,
) {
    if sw == 0 || sh == 0 || src.len() < sw * sh * 3 {
        return;
    }
    for y in 0..dh {
        let sy = (y * sh) / dh;
        let srow = sy * sw * 3;
        let drow = (y * dst_stride + dst_x0) * 3;
        for x in 0..dw {
            let sx = (x * sw) / dw;
            let si = srow + sx * 3;
            let di = drow + x * 3;
            dst[di] = src[si];
            dst[di + 1] = src[si + 1];
            dst[di + 2] = src[si + 2];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_detection(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    x_off: usize,
    panel_w: usize,
    panel_h: usize,
    sw: usize,
    sh: usize,
    det: &FaceDetection,
    color: [u8; 3],
) {
    if sw == 0 || sh == 0 {
        return;
    }
    let sx = panel_w as f32 / sw as f32;
    let sy = panel_h as f32 / sh as f32;
    let x1 = ((det.x1 * sx) as isize).clamp(0, panel_w as isize - 1) as usize + x_off;
    let y1 = ((det.y1 * sy) as isize).clamp(0, panel_h as isize - 1) as usize;
    let x2 = ((det.x2 * sx) as isize).clamp(0, panel_w as isize - 1) as usize + x_off;
    let y2 = ((det.y2 * sy) as isize).clamp(0, panel_h as isize - 1) as usize;

    let set_px = |buf: &mut [u8], px: usize, py: usize| {
        if px < dst_w && py < dst_h {
            let i = (py * dst_w + px) * 3;
            buf[i] = color[0];
            buf[i + 1] = color[1];
            buf[i + 2] = color[2];
        }
    };

    for t in 0..2 {
        for x in x1..=x2 {
            set_px(dst, x, y1.saturating_add(t));
            set_px(dst, x, y2.saturating_sub(t));
        }
        for y in y1..=y2 {
            set_px(dst, x1.saturating_add(t), y);
            set_px(dst, x2.saturating_sub(t), y);
        }
    }

    for &(kx, ky) in &det.kps {
        let cx = ((kx * sx) as isize).clamp(0, panel_w as isize - 1) as usize + x_off;
        let cy = ((ky * sy) as isize).clamp(0, panel_h as isize - 1) as usize;
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                let px = (cx as isize + dx).max(0) as usize;
                let py = (cy as isize + dy).max(0) as usize;
                set_px(dst, px, py);
            }
        }
    }
}

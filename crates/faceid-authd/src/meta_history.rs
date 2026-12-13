//! Non-sensitive template metadata (`.meta.json`), unlock history (`history.jsonl`),
//! and live side-by-side RGB + IR preview frame compositing (`preview.rgb`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use faceid_core::profile::ProfileBank;
use faceid_onnx::FaceDetection;

pub const PREVIEW_W: usize = 720;
pub const PREVIEW_H: usize = 270;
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

/// Composite a 720x270 RGB24 live preview: left 354x270 = RGB camera, right 354x270 = IR camera
/// with a 12px dark gap, aspect-preserving center-crop + bilinear scaling (ZERO stretching),
/// and Face ID style L-shaped corner brackets around detected faces.
pub fn write_preview_frame(
    rgb_frame: Option<(&[u8], usize, usize, Option<&FaceDetection>)>,
    ir_frame: Option<(&[u8], usize, usize, Option<&FaceDetection>)>,
) {
    let gap = 12usize;
    let panel_w = (PREVIEW_W - gap) / 2;
    let right_x0 = panel_w + gap;
    let mut canvas = vec![20u8; PREVIEW_W * PREVIEW_H * 3];

    if let Some((buf, sw, sh, det)) = rgb_frame {
        let crop = blit_cover_bilinear(&mut canvas, PREVIEW_W, 0, panel_w, PREVIEW_H, buf, sw, sh);
        if let Some(d) = det {
            draw_corner_brackets(
                &mut canvas,
                PREVIEW_W,
                PREVIEW_H,
                0,
                panel_w,
                PREVIEW_H,
                crop,
                d,
                [52, 211, 153], // emerald
            );
        }
    }
    if let Some((buf, sw, sh, det)) = ir_frame {
        let crop = blit_cover_bilinear(&mut canvas, PREVIEW_W, right_x0, panel_w, PREVIEW_H, buf, sw, sh);
        if let Some(d) = det {
            draw_corner_brackets(
                &mut canvas,
                PREVIEW_W,
                PREVIEW_H,
                right_x0,
                panel_w,
                PREVIEW_H,
                crop,
                d,
                [56, 189, 248], // sky cyan
            );
        }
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

#[derive(Clone, Copy)]
struct CropRect {
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
}

/// Aspect-preserving center-crop ("cover") + bilinear interpolation. Never stretches the image.
#[allow(clippy::too_many_arguments)]
fn blit_cover_bilinear(
    dst: &mut [u8],
    dst_stride: usize,
    dst_x0: usize,
    dw: usize,
    dh: usize,
    src: &[u8],
    sw: usize,
    sh: usize,
) -> CropRect {
    if sw < 2 || sh < 2 || dw == 0 || dh == 0 || src.len() < sw * sh * 3 {
        return CropRect { x0: 0.0, y0: 0.0, w: sw as f32, h: sh as f32 };
    }
    let src_aspect = sw as f32 / sh as f32;
    let dst_aspect = dw as f32 / dh as f32;
    let (cw, ch, cx0, cy0) = if src_aspect > dst_aspect {
        let cw = sh as f32 * dst_aspect;
        (cw, sh as f32, (sw as f32 - cw) * 0.5, 0.0)
    } else {
        let ch = sw as f32 / dst_aspect;
        (sw as f32, ch, 0.0, (sh as f32 - ch) * 0.5)
    };

    let max_x = (sw - 2) as f32;
    let max_y = (sh - 2) as f32;

    for y in 0..dh {
        let fy = (cy0 + ((y as f32 + 0.5) / dh as f32) * ch - 0.5).clamp(0.0, max_y);
        let y0 = fy.floor() as usize;
        let wy = fy - y0 as f32;
        let wy0 = 1.0 - wy;
        let drow = (y * dst_stride + dst_x0) * 3;
        for x in 0..dw {
            let fx = (cx0 + ((x as f32 + 0.5) / dw as f32) * cw - 0.5).clamp(0.0, max_x);
            let x0 = fx.floor() as usize;
            let wx = fx - x0 as f32;
            let wx0 = 1.0 - wx;

            let i00 = (y0 * sw + x0) * 3;
            let i01 = i00 + 3;
            let i10 = ((y0 + 1) * sw + x0) * 3;
            let i11 = i10 + 3;
            let di = drow + x * 3;

            for c in 0..3 {
                let top = src[i00 + c] as f32 * wx0 + src[i01 + c] as f32 * wx;
                let bot = src[i10 + c] as f32 * wx0 + src[i11 + c] as f32 * wx;
                dst[di + c] = (top * wy0 + bot * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    CropRect { x0: cx0, y0: cy0, w: cw, h: ch }
}

/// Draw clean Face ID style L-shaped corner brackets using the exact center-crop transform.
#[allow(clippy::too_many_arguments)]
fn draw_corner_brackets(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    x_off: usize,
    panel_w: usize,
    panel_h: usize,
    crop: CropRect,
    det: &FaceDetection,
    color: [u8; 3],
) {
    if crop.w <= 1.0 || crop.h <= 1.0 {
        return;
    }
    let map_x = |sx: f32| -> usize {
        (((sx - crop.x0) / crop.w) * panel_w as f32)
            .round()
            .clamp(0.0, (panel_w - 1) as f32) as usize
            + x_off
    };
    let map_y = |sy: f32| -> usize {
        (((sy - crop.y0) / crop.h) * panel_h as f32)
            .round()
            .clamp(0.0, (panel_h - 1) as f32) as usize
    };

    let x1 = map_x(det.x1);
    let y1 = map_y(det.y1);
    let x2 = map_x(det.x2);
    let y2 = map_y(det.y2);
    if x2 <= x1 + 8 || y2 <= y1 + 8 {
        return;
    }

    let corner = ((x2 - x1).min(y2 - y1) / 5).clamp(10, 26);
    let thick = 3usize;

    let set_px = |buf: &mut [u8], px: usize, py: usize| {
        if px < dst_w && py < dst_h {
            let i = (py * dst_w + px) * 3;
            buf[i] = color[0];
            buf[i + 1] = color[1];
            buf[i + 2] = color[2];
        }
    };

    for t in 0..thick {
        // Top-left & top-right horizontal
        for dx in 0..corner {
            set_px(dst, x1 + dx, y1 + t);
            set_px(dst, x2.saturating_sub(dx), y1 + t);
            // Bottom-left & bottom-right horizontal
            set_px(dst, x1 + dx, y2.saturating_sub(t));
            set_px(dst, x2.saturating_sub(dx), y2.saturating_sub(t));
        }
        // Vertical legs
        for dy in 0..corner {
            set_px(dst, x1 + t, y1 + dy);
            set_px(dst, x2.saturating_sub(t), y1 + dy);
            set_px(dst, x1 + t, y2.saturating_sub(dy));
            set_px(dst, x2.saturating_sub(t), y2.saturating_sub(dy));
        }
    }
}

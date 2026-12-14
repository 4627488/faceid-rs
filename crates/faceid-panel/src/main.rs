//! Pure-Rust, zero-dependency, cross-desktop GTK4 + Libadwaita Face ID Control Panel.
//!
//! Features:
//! - Tab 1 (Faces): Live dual-camera RGB + 850nm IR preview during enrollment, progress bar,
//!   enrolled face list (Face 1, Face 2, ... + adaptive samples) with per-item delete & revoke.
//! - Tab 2 (Unlock History): Chronological unlock log with IR/RGB BioHash scores, EAR, liveness, skew.
//! - Tab 3 (Models & Settings): Language selector, active security thresholds, 4-stage ONNX model
//!   candidate switcher & downloader, hardware detection, and daemon control.

#[cfg(has_gtk4_adw)]
mod gtk_ffi;
mod i18n;

#[cfg(not(has_gtk4_adw))]
fn main() {
    eprintln!(
        "faceid-panel: built without GTK4/Libadwaita headers (install gtk4 & libadwaita-1 dev packages and rebuild)."
    );
    std::process::exit(1);
}

#[cfg(has_gtk4_adw)]
fn main() {
    app::run();
}

#[cfg(has_gtk4_adw)]
mod app {
    use std::cell::RefCell;
    use std::ffi::{CString, c_char, c_int, c_uint, c_void};
    use std::io::{BufRead, BufReader};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;

    use crate::gtk_ffi::*;
    use crate::i18n::{read_saved_lang_pref, save_lang_pref, tr};

    const PREVIEW_W: i32 = 720;
    const PREVIEW_H: i32 = 270;
    const PREVIEW_BYTES: usize = (PREVIEW_W as usize) * (PREVIEW_H as usize) * 3;
    const PREVIEW_PATH: &str = "/run/faceid-rs/preview.rgb";

    const LANG_IDS: &[&str] = &["auto", "zh_CN", "zh_TW", "en"];
    const LANG_LABELS: &[&str] = &[
        "Auto / 自动跟随系统",
        "简体中文 (zh_CN)",
        "繁體中文 (zh_TW)",
        "English (en)",
    ];

    const DET_IDS: &[&str] = &["det_500m.onnx", "det_2.5g.onnx", "det_10g.onnx"];
    const DET_LABELS: &[&str] = &[
        "det_500m.onnx (SCRFD-500M · 2.5 MB · Fast)",
        "det_2.5g.onnx (SCRFD-2.5G · 3.3 MB · Balanced)",
        "det_10g.onnx (SCRFD-10G · 16.9 MB · High Accuracy)",
    ];

    const REC_IDS: &[&str] = &["w600k_r50.onnx", "w600k_mbf.onnx", "glintr100.onnx"];
    const REC_LABELS: &[&str] = &[
        "w600k_r50.onnx (ResNet50 · 167 MB · NPU Recommended)",
        "w600k_mbf.onnx (MobileFaceNet · 13 MB · CPU Lightweight)",
        "glintr100.onnx (ResNet100 · 249 MB · Ultra Accuracy)",
    ];

    const ATT_IDS: &[&str] = &["2d106det.onnx", "disabled"];
    const ATT_LABELS: &[&str] = &[
        "2d106det.onnx (106-pt Open-Eye EAR + Yaw · 4.8 MB)",
        "disabled (Off)",
    ];

    const LIV_IDS: &[&str] = &["minifasnet_v2.onnx", "disabled"];
    const LIV_LABELS: &[&str] = &[
        "minifasnet_v2.onnx (Silent-Face-Anti-Spoofing · 1.7 MB)",
        "disabled (Off)",
    ];

    #[derive(Clone)]
    struct FaceMeta {
        ir_anchors: Vec<u64>,
        rgb_anchors: Vec<u64>,
        ir_adaptive: Vec<u64>,
        rgb_adaptive: Vec<u64>,
    }

    #[derive(Clone)]
    struct HistoryEntry {
        ts: u64,
        ok: bool,
        mode: String,
        ir: f32,
        rgb: f32,
        ear: f32,
        live: f32,
        skew: i64,
        learned: bool,
    }

    enum UiEvent {
        LogLine(String),
        Progress(f64, String),
        Busy(bool),
        Toast(String),
        NeedRefresh,
        DataRefreshed {
            daemon: String,
            npu: String,
            vault: String,
            models_status: String,
            thresholds: String,
            meta: Option<FaceMeta>,
            history: Vec<HistoryEntry>,
        },
    }

    struct UiHandles {
        toast_overlay: *mut AdwToastOverlay,
        spinner: *mut GtkWidget,
        row_daemon: *mut AdwActionRow,
        row_npu: *mut AdwActionRow,
        row_vault: *mut AdwActionRow,
        row_models_status: *mut AdwActionRow,
        row_thresholds: *mut AdwActionRow,
        picture: *mut GtkWidget,
        progress_bar: *mut GtkWidget,
        faces_list: *mut GtkWidget,
        history_list: *mut GtkWidget,
        combo_lang: *mut GtkWidget,
        combo_det: *mut GtkWidget,
        combo_rec: *mut GtkWidget,
        combo_att: *mut GtkWidget,
        combo_liv: *mut GtkWidget,
        text_view: *mut GtkWidget,
        text_buf: *mut GtkTextBuffer,
        action_buttons: Vec<*mut GtkWidget>,
        preview_active: bool,
        tx: Sender<UiEvent>,
        rx: Receiver<UiEvent>,
    }

    thread_local! {
        static UI: RefCell<Option<UiHandles>> = const { RefCell::new(None) };
    }

    fn current_user() -> String {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_else(|_| "root".to_string())
    }

    fn authd_bin() -> &'static str {
        if Path::new("/usr/local/bin/faceid-authd").exists() {
            "/usr/local/bin/faceid-authd"
        } else {
            "faceid-authd"
        }
    }

    fn format_unix_ts(ts: u64) -> String {
        if ts == 0 {
            return "-".to_string();
        }
        Command::new("/usr/bin/date")
            .args(["-d", &format!("@{ts}"), "+%Y-%m-%d %H:%M:%S"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ts.to_string())
    }

    fn parse_u64_array(json: &str, key: &str) -> Vec<u64> {
        let needle = format!("\"{key}\"");
        let Some(pos) = json.find(&needle) else { return Vec::new() };
        let rest = &json[pos + needle.len()..];
        let Some(lb) = rest.find('[') else { return Vec::new() };
        let Some(rb) = rest[lb + 1..].find(']') else { return Vec::new() };
        rest[lb + 1..lb + 1 + rb]
            .split(',')
            .filter_map(|t| t.trim().parse::<u64>().ok())
            .collect()
    }

    fn read_face_meta(user: &str) -> Option<FaceMeta> {
        let path = format!("/var/lib/faceid-rs/{user}.meta.json");
        let text = std::fs::read_to_string(path).ok()?;
        Some(FaceMeta {
            ir_anchors: parse_u64_array(&text, "ir_anchors"),
            rgb_anchors: parse_u64_array(&text, "rgb_anchors"),
            ir_adaptive: parse_u64_array(&text, "ir_adaptive"),
            rgb_adaptive: parse_u64_array(&text, "rgb_adaptive"),
        })
    }

    fn extract_json_val<'a>(line: &'a str, key: &str) -> Option<&'a str> {
        let needle = format!("\"{key}\":");
        let pos = line.find(&needle)?;
        let rest = line[pos + needle.len()..].trim_start();
        if let Some(after_q) = rest.strip_prefix('"') {
            let end = after_q.find('"')?;
            Some(&after_q[..end])
        } else {
            let end = rest.find([',', '}']).unwrap_or(rest.len());
            Some(rest[..end].trim())
        }
    }

    fn read_history(user: &str) -> Vec<HistoryEntry> {
        let Ok(text) = std::fs::read_to_string("/var/lib/faceid-rs/history.jsonl") else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for line in text.lines().rev() {
            if entries.len() >= 40 {
                break;
            }
            if let Some(u) = extract_json_val(line, "user") {
                if u != user {
                    continue;
                }
            }
            let ts = extract_json_val(line, "ts").and_then(|v| v.parse().ok()).unwrap_or(0);
            let ok = extract_json_val(line, "ok") == Some("true");
            let mode = extract_json_val(line, "mode").unwrap_or("unknown").to_string();
            let ir = extract_json_val(line, "ir").and_then(|v| v.parse().ok()).unwrap_or(-1.0);
            let rgb = extract_json_val(line, "rgb").and_then(|v| v.parse().ok()).unwrap_or(-1.0);
            let ear = extract_json_val(line, "ear").and_then(|v| v.parse().ok()).unwrap_or(-1.0);
            let live = extract_json_val(line, "live").and_then(|v| v.parse().ok()).unwrap_or(-1.0);
            let skew = extract_json_val(line, "skew").and_then(|v| v.parse().ok()).unwrap_or(0);
            let learned = extract_json_val(line, "learned") == Some("true");
            entries.push(HistoryEntry {
                ts,
                ok,
                mode,
                ir,
                rgb,
                ear,
                live,
                skew,
                learned,
            });
        }
        entries
    }

    fn read_configured_models_and_thresholds() -> ((String, String, String, String), String) {
        let mut det = "det_500m.onnx".to_string();
        let mut rec = "w600k_r50.onnx".to_string();
        let mut att = "2d106det.onnx".to_string();
        let mut liv = "minifasnet_v2.onnx".to_string();
        let mut ir_t = "0.54".to_string();
        let mut rgb_t = "0.58".to_string();
        let mut dark_t = "0.64".to_string();
        let mut ear_t = "0.26".to_string();
        let mut live_t = "0.70".to_string();

        if let Ok(text) = std::fs::read_to_string("/etc/faceid-rs/config.toml") {
            let mut section = String::new();
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                if line.starts_with('[') && line.ends_with(']') {
                    section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else { continue };
                let k = k.trim();
                let v = v.trim().trim_matches('"').trim_matches('\'');
                match (section.as_str(), k) {
                    ("models", "detector") => det = v.to_string(),
                    ("models", "recognizer") => rec = v.to_string(),
                    ("models", "attention") => att = v.to_string(),
                    ("models", "liveness") => liv = v.to_string(),
                    ("matching", "ir_threshold") => ir_t = v.to_string(),
                    ("matching", "rgb_threshold") => rgb_t = v.to_string(),
                    ("matching", "dark_ir_threshold") => dark_t = v.to_string(),
                    ("security", "attention_ear_min") => ear_t = v.to_string(),
                    ("security", "liveness_min_prob") => live_t = v.to_string(),
                    _ => {}
                }
            }
        }
        let summary = format!("IR ≥ {ir_t}  ·  RGB ≥ {rgb_t}  ·  Dark IR ≥ {dark_t}  ·  EAR ≥ {ear_t}  ·  Live ≥ {live_t}");
        ((det, rec, att, liv), summary)
    }

    fn index_of(slice: &[&str], val: &str) -> c_uint {
        slice.iter().position(|&x| x == val).unwrap_or(0) as c_uint
    }

    unsafe fn set_picture_rgb(picture: *mut GtkWidget, rgb: &[u8]) {
        if rgb.len() != PREVIEW_BYTES {
            return;
        }
        unsafe {
            let bytes = g_bytes_new(rgb.as_ptr().cast::<c_void>(), rgb.len());
            let tex = gdk_memory_texture_new(
                PREVIEW_W,
                PREVIEW_H,
                GDK_MEMORY_R8G8B8,
                bytes,
                (PREVIEW_W as usize) * 3,
            );
            gtk_picture_set_paintable(picture, tex);
            g_object_unref(tex);
            g_bytes_unref(bytes);
        }
    }

    extern "C" fn preview_tick_cb(_data: *mut c_void) -> c_int {
        UI.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(ui) = borrow.as_mut() else { return };
            if let Ok(buf) = std::fs::read(PREVIEW_PATH) {
                if buf.len() == PREVIEW_BYTES {
                    unsafe {
                        set_picture_rgb(ui.picture, &buf);
                        if !ui.preview_active {
                            gtk_widget_set_visible(ui.picture, 1);
                            ui.preview_active = true;
                        }
                    }
                    return;
                }
            }
            if ui.preview_active {
                ui.preview_active = false;
                unsafe { gtk_widget_set_visible(ui.picture, 0) };
            }
        });
        1 // G_SOURCE_CONTINUE
    }

    fn post_event(tx: &Sender<UiEvent>, ev: UiEvent) {
        let _ = tx.send(ev);
        unsafe {
            g_idle_add(drain_events_cb, std::ptr::null_mut());
        }
    }

    struct FaceGroup {
        ts: u64,
        ir_count: usize,
        rgb_count: usize,
    }

    fn group_face_anchors(meta: &FaceMeta) -> Vec<FaceGroup> {
        let mut groups: Vec<FaceGroup> = Vec::new();
        for &ts in &meta.ir_anchors {
            if let Some(g) = groups.iter_mut().find(|g| g.ts.abs_diff(ts) <= 10) {
                g.ir_count += 1;
            } else {
                groups.push(FaceGroup { ts, ir_count: 1, rgb_count: 0 });
            }
        }
        for &ts in &meta.rgb_anchors {
            if let Some(g) = groups.iter_mut().find(|g| g.ts.abs_diff(ts) <= 10) {
                g.rgb_count += 1;
            } else {
                groups.push(FaceGroup { ts, ir_count: 0, rgb_count: 1 });
            }
        }
        groups.sort_by_key(|g| g.ts);
        groups
    }

    unsafe fn rebuild_faces_list(list: *mut GtkWidget, meta: Option<&FaceMeta>) {
        let s = tr();
        unsafe {
            gtk_list_box_remove_all(list);
            let Some(m) = meta else {
                let (row, _) = make_action_row(s.empty_faces_title, s.empty_faces_sub, None, None);
                gtk_list_box_append(list, row);
                return;
            };
            let groups = group_face_anchors(m);
            let adapt_count = m.ir_adaptive.len().max(m.rgb_adaptive.len());
            if groups.is_empty() && adapt_count == 0 {
                let (row, _) = make_action_row(s.empty_faces_title, s.empty_faces_sub, None, None);
                gtk_list_box_append(list, row);
                return;
            }

            for (idx, g) in groups.iter().enumerate() {
                let title = if idx == 0 {
                    s.face_primary_title.to_string()
                } else {
                    format!("{} {}）", s.face_alt_prefix, idx + 1)
                };
                let angles = g.ir_count.max(g.rgb_count);
                let sensor_tag = if g.ir_count > 0 && g.rgb_count > 0 {
                    s.dual_sensor_tag
                } else {
                    s.single_sensor_tag
                };
                let sub = format!(
                    "{angles} {}  ·  {sensor_tag}  ·  {}: {}",
                    s.face_angles_unit,
                    s.enrolled_at_prefix,
                    format_unix_ts(g.ts)
                );
                let (row, btn) =
                    make_action_row(&title, &sub, Some(s.btn_delete), Some("flat"));
                if let Some(b) = btn {
                    connect_clicked_with_data(b, on_delete_face_group, g.ts as usize as *mut c_void);
                }
                gtk_list_box_append(list, row);
            }

            if adapt_count > 0 {
                let latest_ts = m
                    .ir_adaptive
                    .iter()
                    .chain(m.rgb_adaptive.iter())
                    .copied()
                    .max()
                    .unwrap_or(0);
                let sub = format!(
                    "{adapt_count} {}  ·  {}",
                    s.adaptive_samples_unit,
                    format_unix_ts(latest_ts)
                );
                let (row, btn) = make_action_row(
                    s.adaptive_bank_title,
                    &sub,
                    Some(s.btn_reset_adaptive),
                    Some("flat"),
                );
                if let Some(b) = btn {
                    connect_clicked(b, on_clear_adaptive);
                }
                gtk_list_box_append(list, row);
            }
        }
    }

    fn friendly_mode(mode: &str) -> &'static str {
        let s = tr();
        if mode.contains("ir_rgb") {
            s.mode_5layer
        } else if mode.contains("dark") {
            s.mode_dark_ir
        } else if mode.contains("ir_only") {
            s.mode_ir_only
        } else if mode.contains("rgb_only") {
            s.mode_rgb_only
        } else {
            s.mode_nomatch
        }
    }

    unsafe fn rebuild_history_list(list: *mut GtkWidget, history: &[HistoryEntry]) {
        let s = tr();
        unsafe {
            gtk_list_box_remove_all(list);
            if history.is_empty() {
                let (row, _) = make_action_row(s.empty_hist_title, s.empty_hist_sub, None, None);
                gtk_list_box_append(list, row);
                return;
            }
            for h in history {
                let icon = if h.ok { "✅" } else { "❌" };
                let verdict = if h.ok { s.hist_ok } else { s.hist_fail };
                let mode_str = friendly_mode(&h.mode);
                let title = format!("{icon} {verdict}  ·  {mode_str}  ·  {}", format_unix_ts(h.ts));
                let mut parts: Vec<String> = Vec::new();
                if h.ir >= 0.0 {
                    parts.push(format!("IR {:.3}", h.ir));
                }
                if h.rgb >= 0.0 {
                    parts.push(format!("RGB {:.3}", h.rgb));
                }
                if h.ear >= 0.0 {
                    parts.push(format!("EAR {:.2}", h.ear));
                }
                if h.live >= 0.0 {
                    parts.push(format!("Live {:.2}", h.live));
                }
                if h.skew > 0 {
                    parts.push(format!("{}ms", h.skew));
                }
                if h.learned {
                    parts.push(s.hist_learned.to_string());
                }
                let sub = if parts.is_empty() {
                    "-".to_string()
                } else {
                    parts.join("  ·  ")
                };
                let (row, _) = make_action_row(&title, &sub, None, None);
                gtk_list_box_append(list, row);
            }
        }
    }

    extern "C" fn drain_events_cb(_data: *mut c_void) -> c_int {
        let mut need_refresh = false;
        UI.with(|cell| {
            let borrow = cell.borrow();
            let Some(ui) = borrow.as_ref() else { return };
            while let Ok(ev) = ui.rx.try_recv() {
                match ev {
                    UiEvent::LogLine(line) => unsafe {
                        let mut iter = GtkTextIter::default();
                        gtk_text_buffer_get_end_iter(ui.text_buf, &mut iter);
                        let with_nl = format!("{line}\n");
                        let c = cstr(&with_nl);
                        gtk_text_buffer_insert(ui.text_buf, &mut iter, c.as_ptr(), -1);
                        gtk_text_view_scroll_to_iter(ui.text_view, &mut iter, 0.0, 0, 0.0, 1.0);
                    },
                    UiEvent::Progress(frac, text) => unsafe {
                        gtk_progress_bar_set_fraction(ui.progress_bar, frac.clamp(0.0, 1.0));
                        let ct = cstr(&text);
                        gtk_progress_bar_set_text(ui.progress_bar, ct.as_ptr());
                    },
                    UiEvent::Busy(busy) => unsafe {
                        if busy {
                            gtk_spinner_start(ui.spinner);
                        } else {
                            gtk_spinner_stop(ui.spinner);
                        }
                        let sens = if busy { 0 } else { 1 };
                        for &btn in &ui.action_buttons {
                            gtk_widget_set_sensitive(btn, sens);
                        }
                    },
                    UiEvent::Toast(msg) => unsafe {
                        let c = cstr(&msg);
                        let toast = adw_toast_new(c.as_ptr());
                        adw_toast_overlay_add_toast(ui.toast_overlay, toast);
                    },
                    UiEvent::NeedRefresh => {
                        need_refresh = true;
                    }
                    UiEvent::DataRefreshed {
                        daemon,
                        npu,
                        vault,
                        models_status,
                        thresholds,
                        meta,
                        history,
                    } => unsafe {
                        let cd = cstr(&daemon);
                        let cn = cstr(&npu);
                        let cv = cstr(&vault);
                        let cm = cstr(&models_status);
                        let ct = cstr(&thresholds);
                        adw_action_row_set_subtitle(ui.row_daemon, cd.as_ptr());
                        adw_action_row_set_subtitle(ui.row_npu, cn.as_ptr());
                        adw_action_row_set_subtitle(ui.row_vault, cv.as_ptr());
                        adw_action_row_set_subtitle(ui.row_models_status, cm.as_ptr());
                        adw_action_row_set_subtitle(ui.row_thresholds, ct.as_ptr());
                        rebuild_faces_list(ui.faces_list, meta.as_ref());
                        rebuild_history_list(ui.history_list, &history);
                    },
                }
            }
        });
        if need_refresh {
            refresh_all_async();
        }
        0 // G_SOURCE_REMOVE
    }

    fn refresh_all_async() {
        let tx = UI.with(|c| c.borrow().as_ref().map(|u| u.tx.clone()));
        let Some(tx) = tx else { return };
        let s = tr();
        thread::spawn(move || {
            let svc_active = Command::new("systemctl")
                .args(["is-active", "faceid-auth.service"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|_| "unknown".to_string());
            let sock_active = Command::new("systemctl")
                .args(["is-active", "faceid-auth.socket"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|_| "unknown".to_string());
            let daemon = format!(
                "{}: {}  |  {}: {}",
                s.daemon_fmt_service, svc_active, s.daemon_fmt_socket, sock_active
            );

            let ((det, rec, att, liv), thresholds) = read_configured_models_and_thresholds();
            let dir = "/usr/local/share/faceid-models";
            let mut missing: Vec<String> = Vec::new();
            for m in [&det, &rec, &att, &liv] {
                if m != "disabled" && !Path::new(&format!("{dir}/{m}")).exists() {
                    missing.push(m.clone());
                }
            }
            let models_status = if missing.is_empty() {
                format!("{} ({det} · {rec} · {att} · {liv})", s.models_ready_fmt)
            } else {
                format!("{}: {}", s.models_missing_fmt, missing.join(", "))
            };

            let has_npu_dev = Path::new("/dev/accel/accel0").exists();
            let npu = if has_npu_dev && missing.is_empty() && rec != "w600k_mbf.onnx" {
                s.npu_active.to_string()
            } else if has_npu_dev {
                s.npu_no_models.to_string()
            } else {
                s.npu_cpu_fallback.to_string()
            };

            let has_tpm = Command::new("/usr/bin/systemd-creds")
                .arg("has-tpm2")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|st| st.success())
                .unwrap_or(false);
            let user = current_user();
            let cred_path = format!("/var/lib/faceid-rs/{user}.cred");
            let enrolled = Path::new(&cred_path).exists();
            let vault = format!(
                "{}  |  {} '{user}': {}",
                if has_tpm { s.vault_tpm_sealed } else { s.vault_host_key },
                s.vault_user,
                if enrolled { s.vault_enrolled } else { s.vault_not_enrolled }
            );

            let meta = read_face_meta(&user);
            let history = read_history(&user);

            post_event(
                &tx,
                UiEvent::DataRefreshed {
                    daemon,
                    npu,
                    vault,
                    models_status,
                    thresholds,
                    meta,
                    history,
                },
            );
        });
    }

    fn parse_enroll_progress(line: &str) -> Option<(f64, String)> {
        let s = tr();
        if let Some(rest) = line.strip_prefix("PERCENT ") {
            let mut parts = rest.split_whitespace();
            let pct: f64 = parts.next()?.parse().ok()?;
            let rem_tok = parts.next().unwrap_or("");
            let names: Vec<&str> = rem_tok
                .split(',')
                .filter(|k| !k.is_empty())
                .map(|k| match k {
                    "center" => s.pose_front,
                    "left" => s.pose_left,
                    "right" => s.pose_right,
                    "up" => s.pose_up,
                    "down" => s.pose_down,
                    _ => "",
                })
                .filter(|x| !x.is_empty())
                .collect();
            let label = if names.is_empty() || pct >= 100.0 {
                format!("{:.0}%", pct.clamp(0.0, 100.0))
            } else {
                format!("{:.0}% · {}：{}", pct.clamp(0.0, 100.0), s.pose_rotate_prefix, names.join(" · "))
            };
            return Some(((pct / 100.0).clamp(0.02, 1.0), label));
        }
        None
    }

    fn run_command_async(label: &'static str, prog: String, args: Vec<String>, is_enroll: bool) {
        let tx = UI.with(|c| {
            let borrow = c.borrow();
            let ui = borrow.as_ref()?;
            unsafe {
                let c_clear = cstr("");
                gtk_text_buffer_set_text(ui.text_buf, c_clear.as_ptr(), 0);
            }
            Some(ui.tx.clone())
        });
        let Some(tx) = tx else { return };
        let s = tr();

        post_event(&tx, UiEvent::Busy(true));
        if is_enroll {
            post_event(&tx, UiEvent::Progress(0.05, s.preview_enrolling_hint.to_string()));
        }
        post_event(&tx, UiEvent::LogLine(format!(">>> {label}")));

        thread::spawn(move || {
            let mut cmd = Command::new(&prog);
            cmd.args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            match cmd.spawn() {
                Ok(mut child) => {
                    let tx_err = tx.clone();
                    let err_thread = child.stderr.take().map(|stderr| {
                        thread::spawn(move || {
                            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                                post_event(&tx_err, UiEvent::LogLine(line));
                            }
                        })
                    });
                    if let Some(stdout) = child.stdout.take() {
                        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                            if is_enroll {
                                if let Some((f, txt)) = parse_enroll_progress(&line) {
                                    post_event(&tx, UiEvent::Progress(f, txt));
                                }
                            }
                            post_event(&tx, UiEvent::LogLine(line));
                        }
                    }
                    if let Some(h) = err_thread {
                        let _ = h.join();
                    }
                    let ok = child.wait().map(|st| st.success()).unwrap_or(false);
                    if is_enroll {
                        post_event(
                            &tx,
                            UiEvent::Progress(
                                if ok { 1.0 } else { 0.0 },
                                if ok {
                                    format!("{label}: {}", s.toast_ok_suffix)
                                } else {
                                    s.preview_idle_hint.to_string()
                                },
                            ),
                        );
                    }
                    post_event(
                        &tx,
                        UiEvent::Toast(format!(
                            "{label}: {}",
                            if ok { s.toast_ok_suffix } else { s.toast_fail_suffix }
                        )),
                    );
                }
                Err(e) => {
                    post_event(&tx, UiEvent::LogLine(format!("{prog}: {e}")));
                    post_event(&tx, UiEvent::Toast(format!("{label}: {}", s.toast_launch_err)));
                }
            }
            post_event(&tx, UiEvent::Busy(false));
            post_event(&tx, UiEvent::NeedRefresh);
        });
    }

    extern "C" fn on_refresh(_btn: *mut GtkWidget, _data: *mut c_void) {
        refresh_all_async();
    }

    extern "C" fn on_enroll_both(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_enroll,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "enroll".to_string(), user, "both".to_string(), "9".to_string()],
            true,
        );
    }

    extern "C" fn on_test_unlock(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_test,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "test".to_string(), user],
            false,
        );
    }

    extern "C" fn on_probe(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_probe,
            authd_bin().to_string(),
            vec!["probe".to_string()],
            false,
        );
    }

    extern "C" fn on_detect(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_detect,
            authd_bin().to_string(),
            vec!["detect".to_string()],
            false,
        );
    }

    extern "C" fn on_list_models(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_list_models,
            authd_bin().to_string(),
            vec!["models".to_string(), "list".to_string()],
            false,
        );
    }

    extern "C" fn on_delete_face_group(_btn: *mut GtkWidget, data: *mut c_void) {
        let ts = data as usize as u64;
        let user = current_user();
        run_command_async(
            tr().act_delete_face,
            "pkexec".to_string(),
            vec![
                authd_bin().to_string(),
                "templates".to_string(),
                "delete-group".to_string(),
                user,
                ts.to_string(),
            ],
            false,
        );
    }

    extern "C" fn on_clear_adaptive(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_delete_face,
            "pkexec".to_string(),
            vec![
                authd_bin().to_string(),
                "templates".to_string(),
                "clear-adaptive".to_string(),
                user,
            ],
            false,
        );
    }

    extern "C" fn on_clear_history(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_clear_hist,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "history".to_string(), "clear".to_string()],
            false,
        );
    }

    extern "C" fn on_save_lang(_btn: *mut GtkWidget, _data: *mut c_void) {
        let s = tr();
        UI.with(|c| {
            let borrow = c.borrow();
            let Some(ui) = borrow.as_ref() else { return };
            let idx = unsafe { adw_combo_row_get_selected(ui.combo_lang) as usize };
            let code = LANG_IDS.get(idx).copied().unwrap_or("auto");
            let msg = match save_lang_pref(code) {
                Ok(()) => s.toast_lang_saved.to_string(),
                Err(e) => e,
            };
            unsafe {
                let cm = cstr(&msg);
                let toast = adw_toast_new(cm.as_ptr());
                adw_toast_overlay_add_toast(ui.toast_overlay, toast);
            }
        });
    }

    extern "C" fn on_apply_models(_btn: *mut GtkWidget, _data: *mut c_void) {
        let selection = UI.with(|c| {
            let borrow = c.borrow();
            let ui = borrow.as_ref()?;
            unsafe {
                let d = adw_combo_row_get_selected(ui.combo_det) as usize;
                let r = adw_combo_row_get_selected(ui.combo_rec) as usize;
                let a = adw_combo_row_get_selected(ui.combo_att) as usize;
                let l = adw_combo_row_get_selected(ui.combo_liv) as usize;
                Some((
                    DET_IDS.get(d).copied().unwrap_or(DET_IDS[0]).to_string(),
                    REC_IDS.get(r).copied().unwrap_or(REC_IDS[0]).to_string(),
                    ATT_IDS.get(a).copied().unwrap_or(ATT_IDS[0]).to_string(),
                    LIV_IDS.get(l).copied().unwrap_or(LIV_IDS[0]).to_string(),
                ))
            }
        });
        let Some((det, rec, att, liv)) = selection else { return };
        run_command_async(
            tr().act_apply_models,
            "pkexec".to_string(),
            vec![
                authd_bin().to_string(),
                "models".to_string(),
                "apply".to_string(),
                det,
                rec,
                att,
                liv,
            ],
            false,
        );
    }

    extern "C" fn on_restart_daemon(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_restart,
            "pkexec".to_string(),
            vec!["systemctl".to_string(), "restart".to_string(), "faceid-auth.service".to_string()],
            false,
        );
    }

    extern "C" fn on_revoke(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_revoke,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "revoke".to_string(), user],
            false,
        );
    }

    unsafe fn connect_clicked(btn: *mut GtkWidget, cb: extern "C" fn(*mut GtkWidget, *mut c_void)) {
        unsafe { connect_clicked_with_data(btn, cb, std::ptr::null_mut()) };
    }

    unsafe fn connect_clicked_with_data(
        btn: *mut GtkWidget,
        cb: extern "C" fn(*mut GtkWidget, *mut c_void),
        data: *mut c_void,
    ) {
        let sig = cstr("clicked");
        unsafe {
            g_signal_connect_data(
                btn,
                sig.as_ptr(),
                cb as *const c_void,
                data,
                std::ptr::null(),
                0,
            );
        }
    }

    unsafe fn make_action_row(
        title: &str,
        subtitle: &str,
        btn_label: Option<&str>,
        css_class: Option<&str>,
    ) -> (*mut AdwActionRow, Option<*mut GtkWidget>) {
        unsafe {
            let row = adw_action_row_new();
            let ct = cstr(title);
            let cs = cstr(subtitle);
            adw_preferences_row_set_title(row, ct.as_ptr());
            adw_action_row_set_subtitle(row, cs.as_ptr());

            let btn = btn_label.map(|lbl| {
                let cl = cstr(lbl);
                let b = gtk_button_new_with_label(cl.as_ptr());
                gtk_widget_set_valign(b, GTK_ALIGN_CENTER);
                if let Some(cls) = css_class {
                    let cc = cstr(cls);
                    gtk_widget_add_css_class(b, cc.as_ptr());
                }
                adw_action_row_add_suffix(row, b);
                b
            });
            (row, btn)
        }
    }

    unsafe fn make_combo_row(title: &str, subtitle: &str, labels: &[&str], selected: c_uint) -> *mut GtkWidget {
        unsafe {
            let row = adw_combo_row_new();
            let ct = cstr(title);
            let cs = cstr(subtitle);
            adw_preferences_row_set_title(row, ct.as_ptr());
            adw_action_row_set_subtitle(row, cs.as_ptr());

            let cstrings: Vec<CString> = labels.iter().map(|s| cstr(s)).collect();
            let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|c| c.as_ptr()).collect();
            ptrs.push(std::ptr::null());
            let model = gtk_string_list_new(ptrs.as_ptr());
            adw_combo_row_set_model(row, model);
            adw_combo_row_set_selected(row, selected);
            row
        }
    }

    extern "C" fn on_activate(app: *mut AdwApplication, _data: *mut c_void) {
        let s = tr();
        let ((cfg_det, cfg_rec, cfg_att, cfg_liv), _) = read_configured_models_and_thresholds();
        let saved_lang = read_saved_lang_pref();

        unsafe {
            let win = adw_application_window_new(app);
            let wt = cstr(s.app_title);
            gtk_window_set_title(win, wt.as_ptr());
            gtk_window_set_default_size(win, 780, 860);

            let toolbar_view = adw_toolbar_view_new();
            let header = adw_header_bar_new();

            let stack = adw_view_stack_new();
            gtk_widget_set_vexpand(stack, 1);

            let switcher = adw_view_switcher_new();
            adw_view_switcher_set_stack(switcher, stack);
            adw_view_switcher_set_policy(switcher, ADW_VIEW_SWITCHER_POLICY_WIDE);
            adw_header_bar_set_title_widget(header, switcher);

            let spinner = gtk_spinner_new();
            adw_header_bar_pack_end(header, spinner);

            let icon = cstr("view-refresh-symbolic");
            let refresh_btn = gtk_button_new_from_icon_name(icon.as_ptr());
            let tip = cstr(s.refresh_tooltip);
            gtk_widget_set_tooltip_text(refresh_btn, tip.as_ptr());
            connect_clicked(refresh_btn, on_refresh);
            adw_header_bar_pack_end(header, refresh_btn);

            adw_toolbar_view_add_top_bar(toolbar_view, header);

            let mut action_buttons: Vec<*mut GtkWidget> = Vec::new();

            // ==================== TAB 1: FACES & LIVE PREVIEW ====================
            let page_faces = adw_preferences_page_new();

            let grp_status = adw_preferences_group_new();
            let g1_t = cstr(s.grp_status_title);
            adw_preferences_group_set_title(grp_status, g1_t.as_ptr());
            let (row_daemon, _) = make_action_row(s.row_daemon_title, s.checking, None, None);
            let (row_npu, _) = make_action_row(s.row_npu_title, s.checking, None, None);
            let (row_vault, _) = make_action_row(s.row_vault_title, s.checking, None, None);
            adw_preferences_group_add(grp_status, row_daemon);
            adw_preferences_group_add(grp_status, row_npu);
            adw_preferences_group_add(grp_status, row_vault);
            adw_preferences_page_add(page_faces, grp_status);

            // Live Dual-Camera Preview & Enrollment Card
            let grp_preview = adw_preferences_group_new();
            let gp_t = cstr(s.grp_preview_title);
            let gp_d = cstr(s.grp_preview_desc);
            adw_preferences_group_set_title(grp_preview, gp_t.as_ptr());
            adw_preferences_group_set_description(grp_preview, gp_d.as_ptr());

            let preview_card = gtk_box_new(GTK_ORIENTATION_VERTICAL, 10);
            let card_cls = cstr("card");
            gtk_widget_add_css_class(preview_card, card_cls.as_ptr());
            gtk_widget_set_margin_top(preview_card, 4);
            gtk_widget_set_margin_bottom(preview_card, 4);

            let picture = gtk_picture_new();
            gtk_picture_set_can_shrink(picture, 1);
            gtk_picture_set_content_fit(picture, GTK_CONTENT_FIT_CONTAIN);
            gtk_widget_set_halign(picture, GTK_ALIGN_CENTER);
            gtk_widget_set_size_request(picture, 680, 255);
            gtk_widget_set_margin_top(picture, 12);
            gtk_widget_set_margin_start(picture, 12);
            gtk_widget_set_margin_end(picture, 12);
            gtk_widget_set_visible(picture, 0);
            gtk_box_append(preview_card, picture);

            let progress_bar = gtk_progress_bar_new();
            gtk_progress_bar_set_show_text(progress_bar, 1);
            gtk_progress_bar_set_fraction(progress_bar, 0.0);
            let idle_txt = cstr(s.preview_idle_hint);
            gtk_progress_bar_set_text(progress_bar, idle_txt.as_ptr());
            gtk_widget_set_margin_top(progress_bar, 12);
            gtk_widget_set_margin_start(progress_bar, 14);
            gtk_widget_set_margin_end(progress_bar, 14);
            gtk_box_append(preview_card, progress_bar);

            let btn_bar = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 10);
            gtk_widget_set_margin_top(btn_bar, 2);
            gtk_widget_set_margin_bottom(btn_bar, 12);
            gtk_widget_set_margin_start(btn_bar, 14);
            gtk_widget_set_margin_end(btn_bar, 14);

            let c_enr = cstr(s.btn_enroll);
            let b_enroll = gtk_button_new_with_label(c_enr.as_ptr());
            let c_sug = cstr("suggested-action");
            gtk_widget_add_css_class(b_enroll, c_sug.as_ptr());
            gtk_widget_set_hexpand(b_enroll, 1);
            connect_clicked(b_enroll, on_enroll_both);
            action_buttons.push(b_enroll);
            gtk_box_append(btn_bar, b_enroll);

            let c_tst = cstr(s.btn_test);
            let b_test = gtk_button_new_with_label(c_tst.as_ptr());
            gtk_widget_set_hexpand(b_test, 1);
            connect_clicked(b_test, on_test_unlock);
            action_buttons.push(b_test);
            gtk_box_append(btn_bar, b_test);

            let c_prb = cstr(s.btn_probe);
            let b_probe = gtk_button_new_with_label(c_prb.as_ptr());
            connect_clicked(b_probe, on_probe);
            action_buttons.push(b_probe);
            gtk_box_append(btn_bar, b_probe);

            gtk_box_append(preview_card, btn_bar);
            adw_preferences_group_add(grp_preview, preview_card);
            adw_preferences_page_add(page_faces, grp_preview);

            // Enrolled Faces List (Face 1, Face 2, ...)
            let grp_faces = adw_preferences_group_new();
            let gf_t = cstr(s.grp_enrolled_title);
            let gf_d = cstr(s.grp_enrolled_desc);
            adw_preferences_group_set_title(grp_faces, gf_t.as_ptr());
            adw_preferences_group_set_description(grp_faces, gf_d.as_ptr());

            let faces_list = gtk_list_box_new();
            gtk_list_box_set_selection_mode(faces_list, GTK_SELECTION_NONE);
            let boxed_cls = cstr("boxed-list");
            gtk_widget_add_css_class(faces_list, boxed_cls.as_ptr());
            adw_preferences_group_add(grp_faces, faces_list);

            let (r_revoke, b_revoke) = make_action_row(
                s.row_revoke_title,
                s.row_revoke_sub,
                Some(s.btn_revoke),
                Some("destructive-action"),
            );
            gtk_widget_set_margin_top(r_revoke, 8);
            if let Some(b) = b_revoke {
                connect_clicked(b, on_revoke);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_faces, r_revoke);
            adw_preferences_page_add(page_faces, grp_faces);

            let n_fc = cstr("faces");
            let t_fc = cstr(s.tab_faces);
            let i_fc = cstr("avatar-default-symbolic");
            adw_view_stack_add_titled_with_icon(
                stack,
                page_faces,
                n_fc.as_ptr(),
                t_fc.as_ptr(),
                i_fc.as_ptr(),
            );

            // ==================== TAB 2: UNLOCK HISTORY & SCORES ====================
            let page_history = adw_preferences_page_new();

            let grp_hist = adw_preferences_group_new();
            let gh_t = cstr(s.grp_history_title);
            let gh_d = cstr(s.grp_history_desc);
            adw_preferences_group_set_title(grp_hist, gh_t.as_ptr());
            adw_preferences_group_set_description(grp_hist, gh_d.as_ptr());

            let (r_clr, b_clr) = make_action_row(
                s.row_clear_hist_title,
                s.row_clear_hist_sub,
                Some(s.btn_clear_hist),
                Some("destructive-action"),
            );
            if let Some(b) = b_clr {
                connect_clicked(b, on_clear_history);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_hist, r_clr);

            let history_list = gtk_list_box_new();
            gtk_list_box_set_selection_mode(history_list, GTK_SELECTION_NONE);
            gtk_widget_add_css_class(history_list, boxed_cls.as_ptr());
            gtk_widget_set_margin_top(history_list, 10);
            adw_preferences_group_add(grp_hist, history_list);
            adw_preferences_page_add(page_history, grp_hist);

            let n_hs = cstr("history");
            let t_hs = cstr(s.tab_history);
            let i_hs = cstr("document-open-recent-symbolic");
            adw_view_stack_add_titled_with_icon(
                stack,
                page_history,
                n_hs.as_ptr(),
                t_hs.as_ptr(),
                i_hs.as_ptr(),
            );

            // ==================== TAB 3: MODELS & SETTINGS ====================
            let page_settings = adw_preferences_page_new();

            let grp_pref = adw_preferences_group_new();
            let gpr_t = cstr(s.grp_pref_title);
            adw_preferences_group_set_title(grp_pref, gpr_t.as_ptr());

            let combo_lang = make_combo_row(
                s.row_lang_title,
                s.row_lang_sub,
                LANG_LABELS,
                index_of(LANG_IDS, &saved_lang),
            );
            let c_sl = cstr(s.btn_save_lang);
            let b_save_lang = gtk_button_new_with_label(c_sl.as_ptr());
            gtk_widget_set_valign(b_save_lang, GTK_ALIGN_CENTER);
            connect_clicked(b_save_lang, on_save_lang);
            adw_action_row_add_suffix(combo_lang, b_save_lang);
            adw_preferences_group_add(grp_pref, combo_lang);

            let (row_thresholds, _) = make_action_row(s.row_thresh_title, s.checking, None, None);
            adw_preferences_group_add(grp_pref, row_thresholds);

            let (r_restart, b_restart) = make_action_row(
                s.row_restart_title,
                s.row_restart_sub,
                Some(s.btn_restart),
                None,
            );
            if let Some(b) = b_restart {
                connect_clicked(b, on_restart_daemon);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_pref, r_restart);

            let (r_det, b_det) = make_action_row(
                s.row_detect_title,
                s.row_detect_sub,
                Some(s.btn_detect),
                None,
            );
            if let Some(b) = b_det {
                connect_clicked(b, on_detect);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_pref, r_det);
            adw_preferences_page_add(page_settings, grp_pref);

            let grp_models = adw_preferences_group_new();
            let gm_t = cstr(s.grp_models_title);
            let gm_d = cstr(s.grp_models_desc);
            adw_preferences_group_set_title(grp_models, gm_t.as_ptr());
            adw_preferences_group_set_description(grp_models, gm_d.as_ptr());

            let (row_models_status, _) =
                make_action_row(s.row_model_status_title, s.checking, None, None);
            adw_preferences_group_add(grp_models, row_models_status);

            let combo_det = make_combo_row(
                s.row_det_title,
                s.row_det_sub,
                DET_LABELS,
                index_of(DET_IDS, &cfg_det),
            );
            let combo_rec = make_combo_row(
                s.row_rec_title,
                s.row_rec_sub,
                REC_LABELS,
                index_of(REC_IDS, &cfg_rec),
            );
            let combo_att = make_combo_row(
                s.row_att_title,
                s.row_att_sub,
                ATT_LABELS,
                index_of(ATT_IDS, &cfg_att),
            );
            let combo_liv = make_combo_row(
                s.row_liv_title,
                s.row_liv_sub,
                LIV_LABELS,
                index_of(LIV_IDS, &cfg_liv),
            );
            adw_preferences_group_add(grp_models, combo_det);
            adw_preferences_group_add(grp_models, combo_rec);
            adw_preferences_group_add(grp_models, combo_att);
            adw_preferences_group_add(grp_models, combo_liv);

            let (r_apply, b_apply) = make_action_row(
                s.row_apply_title,
                s.row_apply_sub,
                Some(s.btn_apply_models),
                Some("suggested-action"),
            );
            if let Some(b) = b_apply {
                connect_clicked(b, on_apply_models);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_models, r_apply);

            let (r_list, b_list) = make_action_row(
                s.row_list_models_title,
                s.row_list_models_sub,
                Some(s.btn_list_models),
                None,
            );
            if let Some(b) = b_list {
                connect_clicked(b, on_list_models);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_models, r_list);
            adw_preferences_page_add(page_settings, grp_models);

            let n_st = cstr("settings");
            let t_st = cstr(s.tab_settings);
            let i_st = cstr("emblem-system-symbolic");
            adw_view_stack_add_titled_with_icon(
                stack,
                page_settings,
                n_st.as_ptr(),
                t_st.as_ptr(),
                i_st.as_ptr(),
            );

            // ==================== SHARED BOTTOM DIAGNOSTIC CONSOLE ====================
            let text_view = gtk_text_view_new();
            gtk_text_view_set_editable(text_view, 0);
            gtk_text_view_set_monospace(text_view, 1);
            gtk_text_view_set_wrap_mode(text_view, GTK_WRAP_WORD_CHAR);
            gtk_widget_set_margin_top(text_view, 6);
            gtk_widget_set_margin_bottom(text_view, 6);
            gtk_widget_set_margin_start(text_view, 10);
            gtk_widget_set_margin_end(text_view, 10);

            let text_buf = gtk_text_view_get_buffer(text_view);
            let init_msg = cstr(s.log_ready);
            gtk_text_buffer_set_text(text_buf, init_msg.as_ptr(), -1);

            let sw = gtk_scrolled_window_new();
            gtk_scrolled_window_set_min_content_height(sw, 105);
            gtk_scrolled_window_set_child(sw, text_view);
            gtk_widget_set_margin_top(sw, 4);
            gtk_widget_set_margin_bottom(sw, 10);
            gtk_widget_set_margin_start(sw, 16);
            gtk_widget_set_margin_end(sw, 16);
            gtk_widget_add_css_class(sw, card_cls.as_ptr());

            let root_box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
            gtk_box_append(root_box, stack);
            gtk_box_append(root_box, sw);

            let toast_overlay = adw_toast_overlay_new();
            adw_toast_overlay_set_child(toast_overlay, root_box);
            adw_toolbar_view_set_content(toolbar_view, toast_overlay);
            adw_application_window_set_content(win, toolbar_view);

            let (tx, rx) = mpsc::channel();
            UI.with(|cell| {
                *cell.borrow_mut() = Some(UiHandles {
                    toast_overlay,
                    spinner,
                    row_daemon,
                    row_npu,
                    row_vault,
                    row_models_status,
                    row_thresholds,
                    picture,
                    progress_bar,
                    faces_list,
                    history_list,
                    combo_lang,
                    combo_det,
                    combo_rec,
                    combo_att,
                    combo_liv,
                    text_view,
                    text_buf,
                    action_buttons,
                    preview_active: false,
                    tx,
                    rx,
                });
            });

            g_timeout_add(66, preview_tick_cb, std::ptr::null_mut());
            gtk_window_present(win);
            refresh_all_async();
        }
    }

    pub fn run() {
        unsafe {
            let app_id = cstr("org.faceid_rs.Panel");
            let app = adw_application_new(app_id.as_ptr(), G_APPLICATION_DEFAULT_FLAGS);
            let sig = cstr("activate");
            g_signal_connect_data(
                app,
                sig.as_ptr(),
                on_activate as *const c_void,
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
            );
            let rc = g_application_run(app, 0, std::ptr::null_mut());
            g_object_unref(app);
            if rc != 0 {
                std::process::exit(rc);
            }
        }
    }
}

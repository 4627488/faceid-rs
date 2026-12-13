//! Pure-Rust, zero-dependency, cross-desktop GTK4 + Libadwaita Face ID Control Panel & Setup Wizard.
//!
//! Works natively across Hyprland, Sway, GNOME, KDE Plasma, XFCE, and any Wayland/X11 desktop.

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
    use crate::i18n::tr;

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

    enum UiEvent {
        LogLine(String),
        Busy(bool),
        Toast(String),
        StatusUpdated {
            daemon: String,
            npu: String,
            vault: String,
            models_status: String,
        },
    }

    struct UiHandles {
        toast_overlay: *mut AdwToastOverlay,
        spinner: *mut GtkWidget,
        row_daemon: *mut AdwActionRow,
        row_npu: *mut AdwActionRow,
        row_vault: *mut AdwActionRow,
        row_models_status: *mut AdwActionRow,
        combo_det: *mut GtkWidget,
        combo_rec: *mut GtkWidget,
        combo_att: *mut GtkWidget,
        combo_liv: *mut GtkWidget,
        text_view: *mut GtkWidget,
        text_buf: *mut GtkTextBuffer,
        action_buttons: Vec<*mut GtkWidget>,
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

    fn read_configured_models() -> (String, String, String, String) {
        let mut det = "det_500m.onnx".to_string();
        let mut rec = "w600k_r50.onnx".to_string();
        let mut att = "2d106det.onnx".to_string();
        let mut liv = "minifasnet_v2.onnx".to_string();

        let Ok(text) = std::fs::read_to_string("/etc/faceid-rs/config.toml") else {
            return (det, rec, att, liv);
        };
        let mut in_models = false;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.starts_with('[') && line.ends_with(']') {
                in_models = line.eq_ignore_ascii_case("[models]");
                continue;
            }
            if !in_models {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let v = v.trim().trim_matches('"').trim_matches('\'');
                match k {
                    "detector" => det = v.to_string(),
                    "recognizer" => rec = v.to_string(),
                    "attention" => att = v.to_string(),
                    "liveness" => liv = v.to_string(),
                    _ => {}
                }
            }
        }
        (det, rec, att, liv)
    }

    fn index_of(slice: &[&str], val: &str) -> c_uint {
        slice.iter().position(|&x| x == val).unwrap_or(0) as c_uint
    }

    fn post_event(tx: &Sender<UiEvent>, ev: UiEvent) {
        let _ = tx.send(ev);
        unsafe {
            g_idle_add(drain_events_cb, std::ptr::null_mut());
        }
    }

    extern "C" fn drain_events_cb(_data: *mut c_void) -> c_int {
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
                    UiEvent::StatusUpdated {
                        daemon,
                        npu,
                        vault,
                        models_status,
                    } => unsafe {
                        let cd = cstr(&daemon);
                        let cn = cstr(&npu);
                        let cv = cstr(&vault);
                        let cm = cstr(&models_status);
                        adw_action_row_set_subtitle(ui.row_daemon, cd.as_ptr());
                        adw_action_row_set_subtitle(ui.row_npu, cn.as_ptr());
                        adw_action_row_set_subtitle(ui.row_vault, cv.as_ptr());
                        adw_action_row_set_subtitle(ui.row_models_status, cm.as_ptr());
                    },
                }
            }
        });
        0 // G_SOURCE_REMOVE
    }

    fn probe_status_async() {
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

            let (det, rec, att, liv) = read_configured_models();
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
                "TPM 2.0: {}  |  {} '{user}': {}",
                if has_tpm { s.vault_tpm_sealed } else { s.vault_host_key },
                s.vault_user,
                if enrolled { s.vault_enrolled } else { s.vault_not_enrolled }
            );

            post_event(
                &tx,
                UiEvent::StatusUpdated {
                    daemon,
                    npu,
                    vault,
                    models_status,
                },
            );
        });
    }

    fn run_command_async(label: &'static str, prog: String, args: Vec<String>) {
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
                            post_event(&tx, UiEvent::LogLine(line));
                        }
                    }
                    if let Some(h) = err_thread {
                        let _ = h.join();
                    }
                    let ok = child.wait().map(|st| st.success()).unwrap_or(false);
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
            probe_status_async();
        });
    }

    extern "C" fn on_refresh(_btn: *mut GtkWidget, _data: *mut c_void) {
        probe_status_async();
    }

    extern "C" fn on_enroll_both(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_enroll,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "enroll".to_string(), user, "both".to_string(), "4".to_string()],
        );
    }

    extern "C" fn on_test_unlock(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_test,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "test".to_string(), user],
        );
    }

    extern "C" fn on_probe(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_probe,
            authd_bin().to_string(),
            vec!["probe".to_string()],
        );
    }

    extern "C" fn on_detect(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_detect,
            authd_bin().to_string(),
            vec!["detect".to_string()],
        );
    }

    extern "C" fn on_list_models(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_list_models,
            authd_bin().to_string(),
            vec!["models".to_string(), "list".to_string()],
        );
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
        );
    }

    extern "C" fn on_restart_daemon(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            tr().act_restart,
            "pkexec".to_string(),
            vec!["systemctl".to_string(), "restart".to_string(), "faceid-auth.service".to_string()],
        );
    }

    extern "C" fn on_revoke(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            tr().act_revoke,
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "revoke".to_string(), user],
        );
    }

    unsafe fn connect_clicked(btn: *mut GtkWidget, cb: extern "C" fn(*mut GtkWidget, *mut c_void)) {
        let sig = cstr("clicked");
        unsafe {
            g_signal_connect_data(
                btn,
                sig.as_ptr(),
                cb as *const c_void,
                std::ptr::null_mut(),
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
        let (cfg_det, cfg_rec, cfg_att, cfg_liv) = read_configured_models();

        unsafe {
            let win = adw_application_window_new(app);
            let wt = cstr(s.app_title);
            gtk_window_set_title(win, wt.as_ptr());
            gtk_window_set_default_size(win, 740, 820);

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

            // ==================== TAB 1: OVERVIEW ====================
            let page_overview = adw_preferences_page_new();

            let grp_status = adw_preferences_group_new();
            let g1_t = cstr(s.grp_status_title);
            let g1_d = cstr(s.grp_status_desc);
            adw_preferences_group_set_title(grp_status, g1_t.as_ptr());
            adw_preferences_group_set_description(grp_status, g1_d.as_ptr());

            let (row_daemon, _) = make_action_row(s.row_daemon_title, s.checking, None, None);
            let (row_npu, _) = make_action_row(s.row_npu_title, s.checking, None, None);
            let (row_vault, _) = make_action_row(s.row_vault_title, s.checking, None, None);
            adw_preferences_group_add(grp_status, row_daemon);
            adw_preferences_group_add(grp_status, row_npu);
            adw_preferences_group_add(grp_status, row_vault);
            adw_preferences_page_add(page_overview, grp_status);

            let grp_bio = adw_preferences_group_new();
            let g2_t = cstr(s.grp_bio_title);
            adw_preferences_group_set_title(grp_bio, g2_t.as_ptr());

            let (r_enroll, b_enroll) = make_action_row(
                s.row_enroll_title,
                s.row_enroll_sub,
                Some(s.btn_enroll),
                Some("suggested-action"),
            );
            if let Some(b) = b_enroll {
                connect_clicked(b, on_enroll_both);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_enroll);

            let (r_test, b_test) =
                make_action_row(s.row_test_title, s.row_test_sub, Some(s.btn_test), None);
            if let Some(b) = b_test {
                connect_clicked(b, on_test_unlock);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_test);

            let (r_probe, b_probe) =
                make_action_row(s.row_probe_title, s.row_probe_sub, Some(s.btn_probe), None);
            if let Some(b) = b_probe {
                connect_clicked(b, on_probe);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_probe);
            adw_preferences_page_add(page_overview, grp_bio);

            let grp_maint = adw_preferences_group_new();
            let g3_t = cstr(s.grp_maint_title);
            adw_preferences_group_set_title(grp_maint, g3_t.as_ptr());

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
            adw_preferences_group_add(grp_maint, r_restart);

            let (r_revoke, b_revoke) = make_action_row(
                s.row_revoke_title,
                s.row_revoke_sub,
                Some(s.btn_revoke),
                Some("destructive-action"),
            );
            if let Some(b) = b_revoke {
                connect_clicked(b, on_revoke);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_maint, r_revoke);
            adw_preferences_page_add(page_overview, grp_maint);

            let n_ov = cstr("overview");
            let t_ov = cstr(s.tab_overview);
            let i_ov = cstr("security-high-symbolic");
            adw_view_stack_add_titled_with_icon(
                stack,
                page_overview,
                n_ov.as_ptr(),
                t_ov.as_ptr(),
                i_ov.as_ptr(),
            );

            // ==================== TAB 2: SETUP & MODEL WIZARD ====================
            let page_wizard = adw_preferences_page_new();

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
            adw_preferences_page_add(page_wizard, grp_models);

            let grp_steps = adw_preferences_group_new();
            let gs_t = cstr(s.grp_steps_title);
            let gs_d = cstr(s.grp_steps_desc);
            adw_preferences_group_set_title(grp_steps, gs_t.as_ptr());
            adw_preferences_group_set_description(grp_steps, gs_d.as_ptr());

            let (r_s1, b_s1) =
                make_action_row(s.row_step1_title, s.row_step1_sub, Some(s.btn_step1), None);
            if let Some(b) = b_s1 {
                connect_clicked(b, on_detect);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_steps, r_s1);

            let (r_s2, b_s2) = make_action_row(
                s.row_step2_title,
                s.row_step2_sub,
                Some(s.btn_step2),
                Some("suggested-action"),
            );
            if let Some(b) = b_s2 {
                connect_clicked(b, on_enroll_both);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_steps, r_s2);

            let (r_s3, b_s3) =
                make_action_row(s.row_step3_title, s.row_step3_sub, Some(s.btn_step3), None);
            if let Some(b) = b_s3 {
                connect_clicked(b, on_test_unlock);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_steps, r_s3);
            adw_preferences_page_add(page_wizard, grp_steps);

            let n_wz = cstr("wizard");
            let t_wz = cstr(s.tab_wizard);
            let i_wz = cstr("system-software-install-symbolic");
            adw_view_stack_add_titled_with_icon(
                stack,
                page_wizard,
                n_wz.as_ptr(),
                t_wz.as_ptr(),
                i_wz.as_ptr(),
            );

            // ==================== SHARED BOTTOM DIAGNOSTIC CONSOLE ====================
            let text_view = gtk_text_view_new();
            gtk_text_view_set_editable(text_view, 0);
            gtk_text_view_set_monospace(text_view, 1);
            gtk_text_view_set_wrap_mode(text_view, GTK_WRAP_WORD_CHAR);
            gtk_widget_set_margin_top(text_view, 8);
            gtk_widget_set_margin_bottom(text_view, 8);
            gtk_widget_set_margin_start(text_view, 10);
            gtk_widget_set_margin_end(text_view, 10);

            let text_buf = gtk_text_view_get_buffer(text_view);
            let init_msg = cstr(s.log_ready);
            gtk_text_buffer_set_text(text_buf, init_msg.as_ptr(), -1);

            let sw = gtk_scrolled_window_new();
            gtk_scrolled_window_set_min_content_height(sw, 130);
            gtk_scrolled_window_set_child(sw, text_view);
            gtk_widget_set_margin_top(sw, 4);
            gtk_widget_set_margin_bottom(sw, 12);
            gtk_widget_set_margin_start(sw, 16);
            gtk_widget_set_margin_end(sw, 16);
            let card_cls = cstr("card");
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
                    combo_det,
                    combo_rec,
                    combo_att,
                    combo_liv,
                    text_view,
                    text_buf,
                    action_buttons,
                    tx,
                    rx,
                });
            });

            gtk_window_present(win);
            probe_status_async();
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

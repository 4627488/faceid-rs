//! Pure-Rust, zero-dependency, cross-desktop GTK4 + Libadwaita Face ID Control Panel.
//!
//! Works natively across Hyprland, Sway, GNOME, KDE Plasma, XFCE, and any Wayland/X11 desktop.

#[cfg(has_gtk4_adw)]
mod gtk_ffi;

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
    use std::ffi::{c_int, c_void};
    use std::io::{BufRead, BufReader};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;

    use crate::gtk_ffi::*;

    enum UiEvent {
        LogLine(String),
        Busy(bool),
        Toast(String),
        StatusUpdated {
            daemon: String,
            npu: String,
            vault: String,
        },
    }

    struct UiHandles {
        toast_overlay: *mut AdwToastOverlay,
        spinner: *mut GtkWidget,
        row_daemon: *mut AdwActionRow,
        row_npu: *mut AdwActionRow,
        row_vault: *mut AdwActionRow,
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
                    UiEvent::StatusUpdated { daemon, npu, vault } => unsafe {
                        let cd = cstr(&daemon);
                        let cn = cstr(&npu);
                        let cv = cstr(&vault);
                        adw_action_row_set_subtitle(ui.row_daemon, cd.as_ptr());
                        adw_action_row_set_subtitle(ui.row_npu, cn.as_ptr());
                        adw_action_row_set_subtitle(ui.row_vault, cv.as_ptr());
                    },
                }
            }
        });
        0 // G_SOURCE_REMOVE
    }

    fn probe_status_async() {
        let tx = UI.with(|c| c.borrow().as_ref().map(|u| u.tx.clone()));
        let Some(tx) = tx else { return };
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
            let daemon = format!("service: {svc_active}  |  socket: {sock_active}");

            let has_npu_dev = Path::new("/dev/accel/accel0").exists();
            let has_models = Path::new("/usr/local/share/faceid-models/w600k_r50.onnx").exists()
                && Path::new("/usr/local/share/faceid-models/2d106det.onnx").exists()
                && Path::new("/usr/local/share/faceid-models/minifasnet_v2.onnx").exists();
            let npu = if has_npu_dev && has_models {
                "Active — ResNet50 ArcFace + 2d106det Attention + MiniFASNetV2".to_string()
            } else if has_npu_dev {
                "Intel NPU detected — optional 5-layer ONNX models not installed".to_string()
            } else {
                "CPU fallback — SCRFD + MobileFaceNet ArcFace".to_string()
            };

            let has_tpm = Command::new("/usr/bin/systemd-creds")
                .arg("has-tpm2")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            let user = current_user();
            let cred_path = format!("/var/lib/faceid-rs/{user}.cred");
            let enrolled = Path::new(&cred_path).exists();
            let vault = format!(
                "TPM 2.0: {}  |  User '{user}': {}",
                if has_tpm { "Sealed (systemd-creds)" } else { "Host Key" },
                if enrolled { "Enrolled (BioHash)" } else { "Not enrolled" }
            );

            post_event(&tx, UiEvent::StatusUpdated { daemon, npu, vault });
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
                    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
                    post_event(
                        &tx,
                        UiEvent::Toast(if ok {
                            format!("{label}: succeeded")
                        } else {
                            format!("{label}: failed or cancelled")
                        }),
                    );
                }
                Err(e) => {
                    post_event(&tx, UiEvent::LogLine(format!("Failed to launch {prog}: {e}")));
                    post_event(&tx, UiEvent::Toast(format!("{label}: launch error")));
                }
            }
            post_event(&tx, UiEvent::Busy(false));
            probe_status_async();
        });
    }

    extern "C" fn on_refresh(_btn: *mut GtkWidget, _data: *mut c_void) {
        probe_status_async();
    }

    extern "C" fn on_enroll_ir(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            "Enroll IR Face",
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "enroll".to_string(), user, "ir".to_string(), "4".to_string()],
        );
    }

    extern "C" fn on_enroll_rgb(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            "Enroll RGB Face",
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "enroll".to_string(), user, "rgb".to_string(), "4".to_string()],
        );
    }

    extern "C" fn on_test_unlock(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            "Live Security Test",
            "pkexec".to_string(),
            vec![authd_bin().to_string(), "test".to_string(), user],
        );
    }

    extern "C" fn on_probe(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            "Probe NPU & Sensors",
            authd_bin().to_string(),
            vec!["probe".to_string()],
        );
    }

    extern "C" fn on_restart_daemon(_btn: *mut GtkWidget, _data: *mut c_void) {
        run_command_async(
            "Restart Face ID Daemon",
            "pkexec".to_string(),
            vec!["systemctl".to_string(), "restart".to_string(), "faceid-auth.service".to_string()],
        );
    }

    extern "C" fn on_revoke(_btn: *mut GtkWidget, _data: *mut c_void) {
        let user = current_user();
        run_command_async(
            "Revoke BioHash Templates",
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

    extern "C" fn on_activate(app: *mut AdwApplication, _data: *mut c_void) {
        unsafe {
            let win = adw_application_window_new(app);
            gtk_window_set_default_size(win, 680, 760);

            let toolbar_view = adw_toolbar_view_new();
            let header = adw_header_bar_new();
            let t_main = cstr("Face ID");
            let t_sub = cstr("Pure-Rust NPU Biometric Security");
            let title_widget = adw_window_title_new(t_main.as_ptr(), t_sub.as_ptr());
            adw_header_bar_set_title_widget(header, title_widget);

            let spinner = gtk_spinner_new();
            adw_header_bar_pack_end(header, spinner);

            let icon = cstr("view-refresh-symbolic");
            let refresh_btn = gtk_button_new_from_icon_name(icon.as_ptr());
            let tip = cstr("Refresh Status");
            gtk_widget_set_tooltip_text(refresh_btn, tip.as_ptr());
            connect_clicked(refresh_btn, on_refresh);
            adw_header_bar_pack_end(header, refresh_btn);

            adw_toolbar_view_add_top_bar(toolbar_view, header);

            let page = adw_preferences_page_new();
            let mut action_buttons: Vec<*mut GtkWidget> = Vec::new();

            // Group 1: System & Hardware Status
            let grp_status = adw_preferences_group_new();
            let g1_t = cstr("Hardware &amp; Security Status");
            let g1_d = cstr("5-Layer Protection: Active IR + Simultaneous RGB + ResNet50 NPU + Attention-Aware + MiniFASNetV2 + TPM 2.0 BioHash");
            adw_preferences_group_set_title(grp_status, g1_t.as_ptr());
            adw_preferences_group_set_description(grp_status, g1_d.as_ptr());

            let (row_daemon, _) = make_action_row("Authentication Daemon", "Checking...", None, None);
            let (row_npu, _) = make_action_row("Intel NPU 5-Layer Engine", "Checking...", None, None);
            let (row_vault, _) = make_action_row("TPM 2.0 BioHash Vault", "Checking...", None, None);
            adw_preferences_group_add(grp_status, row_daemon);
            adw_preferences_group_add(grp_status, row_npu);
            adw_preferences_group_add(grp_status, row_vault);
            adw_preferences_page_add(page, grp_status);

            // Group 2: Biometric Enrollment & Verification
            let grp_bio = adw_preferences_group_new();
            let g2_t = cstr("Biometric Enrollment &amp; Verification");
            adw_preferences_group_set_title(grp_bio, g2_t.as_ptr());

            let (r_ir, b_ir) = make_action_row(
                "Enroll Infrared (IR) Face",
                "Capture 4 active-illuminated IR anchors sealed to TPM 2.0",
                Some("Enroll IR"),
                Some("suggested-action"),
            );
            if let Some(b) = b_ir {
                connect_clicked(b, on_enroll_ir);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_ir);

            let (r_rgb, b_rgb) = make_action_row(
                "Enroll RGB Face",
                "Capture 4 RGB anchors for dual-sensor simultaneous verification",
                Some("Enroll RGB"),
                Some("suggested-action"),
            );
            if let Some(b) = b_rgb {
                connect_clicked(b, on_enroll_rgb);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_rgb);

            let (r_test, b_test) = make_action_row(
                "Test Live Unlock",
                "Verify full 5-layer NPU recognition, EAR attention, and MiniFASNetV2 liveness",
                Some("Run Test"),
                None,
            );
            if let Some(b) = b_test {
                connect_clicked(b, on_test_unlock);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_test);

            let (r_probe, b_probe) = make_action_row(
                "Probe NPU &amp; Sensors",
                "Inspect live Eye Aspect Ratio (EAR), head yaw, and anti-spoofing score",
                Some("Probe"),
                None,
            );
            if let Some(b) = b_probe {
                connect_clicked(b, on_probe);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_bio, r_probe);
            adw_preferences_page_add(page, grp_bio);

            // Group 3: Daemon & Maintenance
            let grp_maint = adw_preferences_group_new();
            let g3_t = cstr("Daemon &amp; Maintenance");
            adw_preferences_group_set_title(grp_maint, g3_t.as_ptr());

            let (r_restart, b_restart) = make_action_row(
                "Restart Face ID Daemon",
                "Reload NPU models and systemd socket listener",
                Some("Restart"),
                None,
            );
            if let Some(b) = b_restart {
                connect_clicked(b, on_restart_daemon);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_maint, r_restart);

            let (r_revoke, b_revoke) = make_action_row(
                "Revoke All BioHash Templates",
                "Permanently shred &amp; delete TPM-sealed templates for current user",
                Some("Revoke"),
                Some("destructive-action"),
            );
            if let Some(b) = b_revoke {
                connect_clicked(b, on_revoke);
                action_buttons.push(b);
            }
            adw_preferences_group_add(grp_maint, r_revoke);
            adw_preferences_page_add(page, grp_maint);

            // Group 4: Live Console Output
            let grp_log = adw_preferences_group_new();
            let g4_t = cstr("Live Diagnostic Output");
            adw_preferences_group_set_title(grp_log, g4_t.as_ptr());

            let text_view = gtk_text_view_new();
            gtk_text_view_set_editable(text_view, 0);
            gtk_text_view_set_monospace(text_view, 1);
            gtk_text_view_set_wrap_mode(text_view, GTK_WRAP_WORD_CHAR);
            gtk_widget_set_margin_top(text_view, 8);
            gtk_widget_set_margin_bottom(text_view, 8);
            gtk_widget_set_margin_start(text_view, 10);
            gtk_widget_set_margin_end(text_view, 10);

            let text_buf = gtk_text_view_get_buffer(text_view);
            let init_msg = cstr("Ready. Select an action above to enroll, test, or probe Face ID.\n");
            gtk_text_buffer_set_text(text_buf, init_msg.as_ptr(), -1);

            let sw = gtk_scrolled_window_new();
            gtk_scrolled_window_set_min_content_height(sw, 150);
            gtk_scrolled_window_set_child(sw, text_view);
            let card_cls = cstr("card");
            gtk_widget_add_css_class(sw, card_cls.as_ptr());
            adw_preferences_group_add(grp_log, sw);
            adw_preferences_page_add(page, grp_log);

            let toast_overlay = adw_toast_overlay_new();
            adw_toast_overlay_set_child(toast_overlay, page);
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

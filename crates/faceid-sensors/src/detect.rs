//! Hardware auto-detection helper (`faceid-authd detect`).

use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug)]
pub struct HardwareReport {
    pub v4l2_devices: Vec<(String, String)>,
    pub msxu_ir_devices: Vec<(String, u8)>,
    pub has_hm1092_ipu: bool,
    pub has_dio5644_emitter: bool,
    pub has_tpm2: bool,
    pub libcamera_cameras: Vec<String>,
}

pub fn detect_hardware() -> HardwareReport {
    let mut v4l2_devices = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/class/video4linux") {
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in names {
            let label = fs::read_to_string(format!("/sys/class/video4linux/{name}/name"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let dev_path = format!("/dev/{name}");
            v4l2_devices.push((dev_path, label));
        }
    }

    let mut msxu_ir_devices = Vec::new();
    for (dev, _) in &v4l2_devices {
        if let Some(unit) = crate::gst_streams::find_msxu_faceauth_unit(dev) {
            msxu_ir_devices.push((dev.clone(), unit));
        }
    }

    let has_hm1092_ipu = Command::new("media-ctl")
        .args(["-d", "/dev/media0", "-p"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("hm1092"))
        .unwrap_or(false);

    let has_dio5644_emitter = Path::new("/sys/bus/i2c/devices/i2c-DIOO5644:00/pulse").exists();

    let has_tpm2 = Command::new("/usr/bin/systemd-creds")
        .arg("has-tpm2")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let mut libcamera_cameras = Vec::new();
    if let Ok(out) = Command::new("cam").arg("-l").output() {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let t = line.trim();
            if t.contains(':') && (t.starts_with("1:") || t.starts_with("2:") || t.starts_with("3:")) {
                libcamera_cameras.push(t.to_string());
            }
        }
    }

    HardwareReport {
        v4l2_devices,
        msxu_ir_devices,
        has_hm1092_ipu,
        has_dio5644_emitter,
        has_tpm2,
        libcamera_cameras,
    }
}

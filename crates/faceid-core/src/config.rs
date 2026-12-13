//! Zero-dependency configuration loader for `/etc/faceid-rs/config.toml`.

use std::path::Path;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/faceid-rs/config.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrBackend {
    Auto,
    UvcV4l2,
    IpuRawHm1092,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RgbBackend {
    Auto,
    UvcV4l2,
    Libcamera,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmitterBackend {
    Auto,
    AutoUvc,
    SysfsPulse,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultBackend {
    Auto,
    Tpm2Creds,
    HostCreds,
    PlainBioHash,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub models_dir: String,
    pub vault_dir: String,
    pub vault_backend: VaultBackend,
    pub socket_path: String,
    pub lock_path: String,

    pub ir_backend: IrBackend,
    pub ir_device: String,
    pub rgb_backend: RgbBackend,
    pub rgb_device: String,
    pub libcamera_name: String,
    pub emitter_backend: EmitterBackend,
    pub emitter_sysfs_path: String,

    pub ir_threshold: f32,
    pub rgb_threshold: f32,
    pub dark_fallback_enabled: bool,
    pub dark_rgb_mean_threshold: f32,
    pub dark_ir_threshold: f32,
    pub max_pair_skew_ms: f64,
    pub max_spatial_delta: f64,
    pub face_timeout_secs: u64,
    pub total_timeout_secs: u64,

    pub adaptive_enabled: bool,
    pub adaptive_max_per_sensor: usize,
    pub adaptive_cooldown_secs: u64,
    pub adaptive_ir_anchor_min: f32,
    pub adaptive_rgb_anchor_min: f32,
    pub adaptive_novelty_max_sim: f32,
    pub adaptive_anchor_floor: f32,

    pub npu_enabled: bool,
    pub npu_cache_dir: String,
    pub attention_enabled: bool,
    pub attention_ear_min: f32,
    pub attention_yaw_max: f32,
    pub liveness_enabled: bool,
    pub liveness_min_prob: f32,

    pub detector_model: String,
    pub recognizer_model: String,
    pub attention_model: String,
    pub liveness_model: String,

    pub idle_unload_secs: u64,
    pub preload_on_startup: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            models_dir: "/usr/local/share/faceid-models".to_string(),
            vault_dir: "/var/lib/faceid-rs".to_string(),
            vault_backend: VaultBackend::Auto,
            socket_path: "/run/faceid-rs/auth.sock".to_string(),
            lock_path: "/run/faceid-rs/capture.lock".to_string(),

            ir_backend: IrBackend::Auto,
            ir_device: "/dev/video2".to_string(),
            rgb_backend: RgbBackend::Auto,
            rgb_device: "/dev/video0".to_string(),
            libcamera_name: String::new(),
            emitter_backend: EmitterBackend::Auto,
            emitter_sysfs_path: "/sys/bus/i2c/devices/i2c-DIOO5644:00/pulse".to_string(),

            ir_threshold: 0.46,
            rgb_threshold: 0.48,
            dark_fallback_enabled: true,
            dark_rgb_mean_threshold: 18.0,
            dark_ir_threshold: 0.58,
            max_pair_skew_ms: 250.0,
            max_spatial_delta: 0.28,
            face_timeout_secs: 5,
            total_timeout_secs: 30,

            adaptive_enabled: true,
            adaptive_max_per_sensor: 8,
            adaptive_cooldown_secs: 60,
            adaptive_ir_anchor_min: 0.62,
            adaptive_rgb_anchor_min: 0.64,
            adaptive_novelty_max_sim: 0.88,
            adaptive_anchor_floor: 0.40,

            npu_enabled: true,
            npu_cache_dir: "/var/cache/faceid-npu".to_string(),
            attention_enabled: true,
            attention_ear_min: 0.22,
            attention_yaw_max: 0.36,
            liveness_enabled: true,
            liveness_min_prob: 0.45,

            detector_model: "det_500m.onnx".to_string(),
            recognizer_model: "w600k_r50.onnx".to_string(),
            attention_model: "2d106det.onnx".to_string(),
            liveness_model: "minifasnet_v2.onnx".to_string(),

            idle_unload_secs: 60,
            preload_on_startup: false,
        }
    }
}

impl Config {
    pub fn load_or_default(path: &str) -> Self {
        if !Path::new(path).exists() {
            return Self::default();
        }
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse_toml(&text),
            Err(_) => Self::default(),
        }
    }

    /// Minimal flat/sectioned TOML parser supporting `#` comments, `[section]`, strings, bools, and numbers.
    pub fn parse_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        let mut section = String::new();
        for raw_line in input.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let full_key = if section.is_empty() {
                key
            } else {
                format!("{section}.{key}")
            };
            let val = unquote(v.trim());
            cfg.apply_kv(&full_key, &val);
        }
        cfg
    }

    fn apply_kv(&mut self, key: &str, val: &str) {
        match key {
            "general.models_dir" | "models_dir" => self.models_dir = val.to_string(),
            "general.vault_dir" | "vault_dir" => self.vault_dir = val.to_string(),
            "general.vault_backend" | "vault_backend" => {
                self.vault_backend = match val.to_ascii_lowercase().as_str() {
                    "tpm2" | "tpm2_creds" => VaultBackend::Tpm2Creds,
                    "host" | "host_creds" => VaultBackend::HostCreds,
                    "plain" | "plain_biohash" => VaultBackend::PlainBioHash,
                    _ => VaultBackend::Auto,
                };
            }
            "general.socket_path" | "socket_path" => self.socket_path = val.to_string(),
            "general.lock_path" | "lock_path" => self.lock_path = val.to_string(),

            "sensors.ir_backend" => {
                self.ir_backend = match val.to_ascii_lowercase().as_str() {
                    "uvc" | "v4l2" | "uvc_v4l2" => IrBackend::UvcV4l2,
                    "ipu_raw_hm1092" | "hm1092" => IrBackend::IpuRawHm1092,
                    "disabled" | "none" => IrBackend::Disabled,
                    _ => IrBackend::Auto,
                };
            }
            "sensors.ir_device" => self.ir_device = val.to_string(),
            "sensors.rgb_backend" => {
                self.rgb_backend = match val.to_ascii_lowercase().as_str() {
                    "uvc" | "v4l2" | "uvc_v4l2" => RgbBackend::UvcV4l2,
                    "libcamera" => RgbBackend::Libcamera,
                    "disabled" | "none" => RgbBackend::Disabled,
                    _ => RgbBackend::Auto,
                };
            }
            "sensors.rgb_device" => self.rgb_device = val.to_string(),
            "sensors.libcamera_name" => self.libcamera_name = val.to_string(),
            "sensors.emitter_backend" => {
                self.emitter_backend = match val.to_ascii_lowercase().as_str() {
                    "auto_uvc" | "uvc" => EmitterBackend::AutoUvc,
                    "sysfs" | "sysfs_pulse" => EmitterBackend::SysfsPulse,
                    "none" | "disabled" => EmitterBackend::None,
                    _ => EmitterBackend::Auto,
                };
            }
            "sensors.emitter_sysfs_path" => self.emitter_sysfs_path = val.to_string(),

            "matching.ir_threshold" => {
                if let Ok(x) = val.parse() { self.ir_threshold = x; }
            }
            "matching.rgb_threshold" => {
                if let Ok(x) = val.parse() { self.rgb_threshold = x; }
            }
            "matching.dark_fallback_enabled" => {
                if let Ok(x) = val.parse() { self.dark_fallback_enabled = x; }
            }
            "matching.dark_rgb_mean_threshold" => {
                if let Ok(x) = val.parse() { self.dark_rgb_mean_threshold = x; }
            }
            "matching.dark_ir_threshold" => {
                if let Ok(x) = val.parse() { self.dark_ir_threshold = x; }
            }
            "matching.max_pair_skew_ms" => {
                if let Ok(x) = val.parse() { self.max_pair_skew_ms = x; }
            }
            "matching.max_spatial_delta" => {
                if let Ok(x) = val.parse() { self.max_spatial_delta = x; }
            }
            "matching.face_timeout_secs" => {
                if let Ok(x) = val.parse() { self.face_timeout_secs = x; }
            }
            "matching.total_timeout_secs" => {
                if let Ok(x) = val.parse() { self.total_timeout_secs = x; }
            }

            "adaptive.enabled" => {
                if let Ok(x) = val.parse() { self.adaptive_enabled = x; }
            }
            "adaptive.max_per_sensor" => {
                if let Ok(x) = val.parse() { self.adaptive_max_per_sensor = x; }
            }
            "adaptive.cooldown_secs" => {
                if let Ok(x) = val.parse() { self.adaptive_cooldown_secs = x; }
            }
            "adaptive.ir_anchor_min" => {
                if let Ok(x) = val.parse() { self.adaptive_ir_anchor_min = x; }
            }
            "adaptive.rgb_anchor_min" => {
                if let Ok(x) = val.parse() { self.adaptive_rgb_anchor_min = x; }
            }
            "adaptive.novelty_max_sim" => {
                if let Ok(x) = val.parse() { self.adaptive_novelty_max_sim = x; }
            }
            "adaptive.anchor_floor" => {
                if let Ok(x) = val.parse() { self.adaptive_anchor_floor = x; }
            }

            "npu.enabled" | "security.npu_enabled" => {
                if let Ok(x) = val.parse() { self.npu_enabled = x; }
            }
            "npu.cache_dir" | "security.npu_cache_dir" => self.npu_cache_dir = val.to_string(),
            "security.attention_enabled" | "npu.attention_enabled" => {
                if let Ok(x) = val.parse() { self.attention_enabled = x; }
            }
            "security.attention_ear_min" | "npu.attention_ear_min" => {
                if let Ok(x) = val.parse() { self.attention_ear_min = x; }
            }
            "security.attention_yaw_max" | "npu.attention_yaw_max" => {
                if let Ok(x) = val.parse() { self.attention_yaw_max = x; }
            }
            "security.liveness_enabled" | "npu.liveness_enabled" => {
                if let Ok(x) = val.parse() { self.liveness_enabled = x; }
            }
            "security.liveness_min_prob" | "npu.liveness_min_prob" => {
                if let Ok(x) = val.parse() { self.liveness_min_prob = x; }
            }

            "models.detector" => self.detector_model = val.to_string(),
            "models.recognizer" => self.recognizer_model = val.to_string(),
            "models.attention" => self.attention_model = val.to_string(),
            "models.liveness" => self.liveness_model = val.to_string(),

            "daemon.idle_unload_secs" => {
                if let Ok(x) = val.parse() { self.idle_unload_secs = x; }
            }
            "daemon.preload_on_startup" => {
                if let Ok(x) = val.parse() { self.preload_on_startup = x; }
            }
            _ => {}
        }
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut quote_ch = '"';
    for (i, ch) in line.char_indices() {
        if in_quotes {
            if ch == quote_ch {
                in_quotes = false;
            }
        } else if ch == '"' || ch == '\'' {
            in_quotes = true;
            quote_ch = ch;
        } else if ch == '#' {
            return &line[..i];
        }
    }
    line
}

fn unquote(s: &str) -> String {
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sectioned_toml() {
        let toml = r#"
            [general]
            vault_backend = "tpm2"
            vault_dir = "/var/lib/faceid-rs"

            [sensors]
            ir_backend = "uvc"
            ir_device = "/dev/video4" # comment
            rgb_backend = "libcamera"
            libcamera_name = "\\_SB_.PC00.LNK0"

            [matching]
            ir_threshold = 0.52
            dark_fallback_enabled = false

            [adaptive]
            enabled = true
            max_per_sensor = 6
        "#;
        let cfg = Config::parse_toml(toml);
        assert_eq!(cfg.vault_backend, VaultBackend::Tpm2Creds);
        assert_eq!(cfg.ir_backend, IrBackend::UvcV4l2);
        assert_eq!(cfg.ir_device, "/dev/video4");
        assert_eq!(cfg.rgb_backend, RgbBackend::Libcamera);
        assert_eq!(cfg.libcamera_name, r"\\_SB_.PC00.LNK0");
        assert!((cfg.ir_threshold - 0.52).abs() < 1e-6);
        assert!(!cfg.dark_fallback_enabled);
        assert_eq!(cfg.adaptive_max_per_sensor, 6);
    }
}

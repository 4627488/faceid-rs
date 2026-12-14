//! Pluggable IR and RGB sensor traits & backends.

pub mod detect;
pub mod gst_streams;
pub mod ipu_hm1092;

use std::time::Instant;

use faceid_core::config::{Config, IrBackend, RgbBackend};

/// Normalized RGB888 frame captured from any IR or RGB camera backend.
#[derive(Clone)]
pub struct Frame {
    pub rgb: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Backend-specific illumination metric:
    /// - For IR: dynamic range span (p98 - p2)
    /// - For RGB: raw luminance mean (0..255)
    pub metric: f32,
    pub captured_at: Instant,
}

pub trait IrSource: Send {
    fn backend_name(&self) -> &'static str;
    fn trigger_emitter_if_ready(&mut self);
    fn has_active_emitter(&self) -> bool;
    fn min_illuminated_span(&self) -> f32;
    fn read_frame(&mut self, timeout_ms: i32) -> Option<Frame>;
}

pub trait RgbSource: Send {
    fn backend_name(&self) -> &'static str;
    fn latest_frame(&self) -> Option<Frame>;
}

impl IrSource for ipu_hm1092::Hm1092IrCamera {
    fn backend_name(&self) -> &'static str {
        "ipu_raw_hm1092"
    }

    fn trigger_emitter_if_ready(&mut self) {
        self.trigger_pulse_if_ready();
    }

    fn has_active_emitter(&self) -> bool {
        self.has_illuminator()
    }

    fn min_illuminated_span(&self) -> f32 {
        90.0
    }

    fn read_frame(&mut self, timeout_ms: i32) -> Option<Frame> {
        let (rgb, span, ts) = self.read_rgb_frame(timeout_ms)?;
        Some(Frame {
            rgb,
            width: ipu_hm1092::OUT_WIDTH,
            height: ipu_hm1092::OUT_HEIGHT,
            metric: span,
            captured_at: ts,
        })
    }
}

pub fn open_rgb_source(cfg: &Config) -> Result<Option<Box<dyn RgbSource>>, String> {
    open_rgb_source_for_uid(cfg, None)
}

fn pipewire_libcamera_target(libcamera_name: &str) -> String {
    if libcamera_name.is_empty() {
        return String::new();
    }
    // PipeWire's spa-libcamera names nodes as `libcamera_input.<name_with_backslash_replaced_by_underscore>`
    let normalized = libcamera_name.replace("\\\\", "\\");
    format!("libcamera_input.{}", normalized.replace('\\', "_"))
}

pub fn open_rgb_source_for_uid(
    cfg: &Config,
    target_uid: Option<u32>,
) -> Result<Option<Box<dyn RgbSource>>, String> {
    let try_pw = |cam_name: &str| -> Option<Box<dyn RgbSource>> {
        let uid = target_uid?;
        let rt_dir = format!("/run/user/{uid}");
        if !std::path::Path::new(&format!("{rt_dir}/pipewire-0")).exists() {
            return None;
        }
        let target = pipewire_libcamera_target(cam_name);
        gst_streams::LiveRgbStream::start_pipewire(&target, &rt_dir)
            .ok()
            .map(|s| Box::new(s) as Box<dyn RgbSource>)
    };

    match cfg.rgb_backend {
        RgbBackend::Disabled => Ok(None),
        RgbBackend::UvcV4l2 => Ok(Some(Box::new(gst_streams::LiveRgbStream::start_v4l2(
            &cfg.rgb_device,
        )?))),
        RgbBackend::Libcamera => {
            if let Some(pw) = try_pw(&cfg.libcamera_name) {
                return Ok(Some(pw));
            }
            Ok(Some(Box::new(gst_streams::LiveRgbStream::start_libcamera(
                &cfg.libcamera_name,
            )?)))
        }
        RgbBackend::Auto => {
            if !cfg.libcamera_name.is_empty() {
                if let Some(pw) = try_pw(&cfg.libcamera_name) {
                    return Ok(Some(pw));
                }
                return Ok(Some(Box::new(gst_streams::LiveRgbStream::start_libcamera(
                    &cfg.libcamera_name,
                )?)));
            }
            if !detect::detect_hardware().has_hm1092_ipu {
                if let Ok(stream) = gst_streams::LiveRgbStream::start_v4l2(&cfg.rgb_device) {
                    return Ok(Some(Box::new(stream)));
                }
            }
            if let Some(pw) = try_pw("") {
                return Ok(Some(pw));
            }
            Ok(Some(Box::new(gst_streams::LiveRgbStream::start_libcamera(
                "",
            )?)))
        }
    }
}

pub fn open_ir_source(cfg: &Config) -> Result<Option<Box<dyn IrSource>>, String> {
    match cfg.ir_backend {
        IrBackend::Disabled => Ok(None),
        IrBackend::IpuRawHm1092 => Ok(Some(Box::new(ipu_hm1092::Hm1092IrCamera::open()?))),
        IrBackend::UvcV4l2 => Ok(Some(Box::new(gst_streams::UvcIrStream::start(
            &cfg.ir_device,
            &cfg.emitter_sysfs_path,
        )?))),
        IrBackend::Auto => {
            if let Ok(hm) = ipu_hm1092::Hm1092IrCamera::open() {
                return Ok(Some(Box::new(hm)));
            }
            Ok(Some(Box::new(gst_streams::UvcIrStream::start(
                &cfg.ir_device,
                &cfg.emitter_sysfs_path,
            )?)))
        }
    }
}

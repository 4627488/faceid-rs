//! Standard Linux UVC V4L2 (IR & RGB) and libcamera RGB streaming backends
//! using GStreamer (`gst-launch-1.0`) for broad format compatibility (GRAY8/GRAY16/YUYV/MJPG/MIPI),
//! plus native Microsoft UVC 1.5 `MSXU_CONTROL_FACE_AUTHENTICATION` alternating-frame IR illumination.

use std::ffi::{c_int, c_ulong, c_void};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Frame, IrSource, RgbSource};

pub const STREAM_WIDTH: usize = 640;
pub const STREAM_HEIGHT: usize = 360;
const FRAME_BYTES: usize = STREAM_WIDTH * STREAM_HEIGHT * 3;

// Linux UVC Extension Unit ioctl (`UVCIOC_CTRL_QUERY` on x86_64/arm64)
const UVCIOC_CTRL_QUERY: c_ulong = 0xc010_7521;
const UVC_SET_CUR: u8 = 0x01;
const UVC_GET_CUR: u8 = 0x81;
const UVC_GET_MAX: u8 = 0x83;
const UVC_GET_LEN: u8 = 0x85;

// Microsoft Camera Control Extension Unit (`MS_CAMERA_CONTROL_XU`)
// GUID {0f3f95dc-2632-4c4e-92c9-a04782f43bc8} in USB little-endian byte order
const MS_CAMERA_CONTROL_XU_GUID: [u8; 16] = [
    0xdc, 0x95, 0x3f, 0x0f, 0x32, 0x26, 0x4e, 0x4c, 0x92, 0xc9, 0xa0, 0x47, 0x82, 0xf4, 0x3b,
    0xc8,
];
const MSXU_SELECTOR_FACE_AUTHENTICATION: u8 = 0x06;
const FACEAUTH_MODE_ALTERNATIVE_FRAME_ILLUMINATION: u8 = 0x02;

#[repr(C)]
struct UvcXuControlQuery {
    unit: u8,
    selector: u8,
    query: u8,
    _pad: u8,
    size: u16,
    _pad2: u16,
    data: *mut u8,
}

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

fn uvc_xu_query(fd: c_int, unit: u8, selector: u8, query: u8, buf: &mut [u8]) -> bool {
    let mut q = UvcXuControlQuery {
        unit,
        selector,
        query,
        _pad: 0,
        size: buf.len() as u16,
        _pad2: 0,
        data: buf.as_mut_ptr(),
    };
    unsafe { ioctl(fd, UVCIOC_CTRL_QUERY, (&mut q as *mut UvcXuControlQuery).cast::<c_void>()) == 0 }
}

/// Parse raw USB descriptor bytes and return the unit ID of Microsoft's
/// `MS_CAMERA_CONTROL_XU` supporting selector 6 (`MSXU_CONTROL_FACE_AUTHENTICATION`)
/// on `target_iface`.
fn parse_msxu_faceauth_unit(desc: &[u8], target_iface: u8) -> Option<u8> {
    let mut i = 0usize;
    let mut cur_iface: Option<u8> = None;
    while i + 2 <= desc.len() {
        let blen = desc[i] as usize;
        if blen < 2 || i + blen > desc.len() {
            break;
        }
        let btype = desc[i + 1];
        if btype == 4 && blen >= 9 {
            cur_iface = Some(desc[i + 2]);
        } else if btype == 36 && blen >= 24 && desc[i + 2] == 6 && cur_iface == Some(target_iface) {
            let unit_id = desc[i + 3];
            let guid = &desc[i + 4..i + 20];
            if guid == MS_CAMERA_CONTROL_XU_GUID {
                let nr_in = desc[i + 21] as usize;
                let ctrl_size_idx = i + 22 + nr_in;
                if ctrl_size_idx < i + blen {
                    let ctrl_size = desc[ctrl_size_idx] as usize;
                    let ctrls_start = ctrl_size_idx + 1;
                    if ctrl_size >= 1 && ctrls_start < i + blen {
                        // Selector 6 corresponds to bit 5 (0x20) in bmControls[0]
                        if (desc[ctrls_start] & 0x20) != 0 {
                            return Some(unit_id);
                        }
                    }
                }
            }
        }
        i += blen;
    }
    None
}

/// Discover the Microsoft `MS_CAMERA_CONTROL_XU` unit ID supporting selector 6
/// (`MSXU_CONTROL_FACE_AUTHENTICATION`) for a V4L2 video capture node (e.g. `/dev/video2`).
pub fn find_msxu_faceauth_unit(device: &str) -> Option<u8> {
    let dev_name = Path::new(device).file_name()?.to_str()?;
    // Skip UVC metadata nodes (index != 0) so only primary capture nodes match.
    if let Ok(idx) = fs::read_to_string(format!("/sys/class/video4linux/{dev_name}/index")) {
        if idx.trim() != "0" {
            return None;
        }
    }
    let iface_str =
        fs::read_to_string(format!("/sys/class/video4linux/{dev_name}/device/bInterfaceNumber"))
            .ok()?;
    let target_iface = u8::from_str_radix(iface_str.trim(), 16).ok()?;
    let desc =
        fs::read(format!("/sys/class/video4linux/{dev_name}/device/../descriptors")).ok()?;
    parse_msxu_faceauth_unit(&desc, target_iface)
}

/// RAII guard that enables hardware-timed alternating-frame IR illumination via
/// `MSXU_CONTROL_FACE_AUTHENTICATION` and unconditionally restores the previous mode on drop.
struct MsxuFaceAuthGuard {
    device: String,
    unit: u8,
    orig_payload: Vec<u8>,
}

impl MsxuFaceAuthGuard {
    fn try_enable(device: &str) -> Option<Self> {
        let unit = find_msxu_faceauth_unit(device)?;
        let file = OpenOptions::new().read(true).write(true).open(device).ok()?;
        let fd = file.as_raw_fd();

        let mut len_buf = [0u8; 2];
        if !uvc_xu_query(fd, unit, MSXU_SELECTOR_FACE_AUTHENTICATION, UVC_GET_LEN, &mut len_buf) {
            return None;
        }
        let len = u16::from_le_bytes(len_buf) as usize;
        if !(3..=64).contains(&len) {
            return None;
        }

        let mut cur = vec![0u8; len];
        let mut max = vec![0u8; len];
        if !uvc_xu_query(fd, unit, MSXU_SELECTOR_FACE_AUTHENTICATION, UVC_GET_CUR, &mut cur)
            || !uvc_xu_query(fd, unit, MSXU_SELECTOR_FACE_AUTHENTICATION, UVC_GET_MAX, &mut max)
        {
            return None;
        }
        // Check that hardware advertises ALTERNATIVE_FRAME_ILLUMINATION (bit 1 = 0x02)
        if (max[2] & FACEAUTH_MODE_ALTERNATIVE_FRAME_ILLUMINATION) == 0 {
            return None;
        }

        let mut enable = cur.clone();
        enable[2] = FACEAUTH_MODE_ALTERNATIVE_FRAME_ILLUMINATION;
        if !uvc_xu_query(fd, unit, MSXU_SELECTOR_FACE_AUTHENTICATION, UVC_SET_CUR, &mut enable) {
            return None;
        }
        Some(Self {
            device: device.to_string(),
            unit,
            orig_payload: cur,
        })
    }
}

impl Drop for MsxuFaceAuthGuard {
    fn drop(&mut self) {
        if let Ok(file) = OpenOptions::new().read(true).write(true).open(&self.device) {
            let mut restore = self.orig_payload.clone();
            let _ = uvc_xu_query(
                file.as_raw_fd(),
                self.unit,
                MSXU_SELECTOR_FACE_AUTHENTICATION,
                UVC_SET_CUR,
                &mut restore,
            );
        }
    }
}

pub struct LiveRgbStream {
    backend: &'static str,
    child: Option<Child>,
    thread: Option<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Frame>>>,
}

impl LiveRgbStream {
    pub fn start_libcamera(camera_name: &str) -> Result<Self, String> {
        let mut args: Vec<String> = vec!["-q".into(), "libcamerasrc".into()];
        if !camera_name.is_empty() {
            // gst-launch-1.0 unescapes `\` in property values, so `\_SB_...` must be passed as `\\_SB_...`.
            let normalized = camera_name.replace("\\\\", "\\");
            let escaped = normalized.replace('\\', "\\\\");
            args.push(format!("camera-name={escaped}"));
        }
        args.extend([
            "!".into(),
            "videoconvert".into(),
            "!".into(),
            "videoscale".into(),
            "!".into(),
            format!("video/x-raw,format=RGB,width={STREAM_WIDTH},height={STREAM_HEIGHT}"),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ]);
        Self::spawn_gst("libcamera_rgb", &args, true, true, false)
    }

    pub fn start_v4l2(device: &str) -> Result<Self, String> {
        if !Path::new(device).exists() {
            return Err(format!("V4L2 RGB device {device} does not exist"));
        }
        let args: Vec<String> = vec![
            "-q".into(),
            "v4l2src".into(),
            format!("device={device}"),
            "!".into(),
            "videoconvert".into(),
            "!".into(),
            "videoscale".into(),
            "!".into(),
            format!("video/x-raw,format=RGB,width={STREAM_WIDTH},height={STREAM_HEIGHT}"),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ];
        Self::spawn_gst("uvc_v4l2_rgb", &args, true, true, false)
    }

    fn spawn_gst(
        backend: &'static str,
        args: &[String],
        mirror: bool,
        gamma_boost: bool,
        alternating_ir_filter: bool,
    ) -> Result<Self, String> {
        let mut child = Command::new("/usr/bin/gst-launch-1.0")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("PATH", "/usr/bin:/usr/local/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", "/tmp")
            .env("XDG_CACHE_HOME", "/tmp")
            .env("XDG_RUNTIME_DIR", "/tmp")
            .spawn()
            .map_err(|e| format!("spawn gst-launch-1.0 ({backend}) failed: {e}"))?;

        let mut stdout = child.stdout.take().ok_or("no gst stdout")?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let latest: Arc<Mutex<Option<Frame>>> = Arc::new(Mutex::new(None));
        let latest_bg = Arc::clone(&latest);

        let handle = thread::spawn(move || {
            let mut raw = vec![0u8; FRAME_BYTES];
            let mut out = vec![0u8; FRAME_BYTES];
            let mut frame_idx = 0u32;
            let mut prev_mean: Option<f32> = None;
            while !stop_bg.load(Ordering::Acquire) {
                if stdout.read_exact(&mut raw).is_err() {
                    break;
                }
                frame_idx += 1;
                let mut sum: u64 = 0;
                let mut hist = [0u32; 256];
                let mut samples = 0u32;
                for &b in raw.iter().step_by(19) {
                    sum += b as u64;
                    hist[b as usize] += 1;
                    samples += 1;
                }
                let raw_mean = (sum as f32) / (samples.max(1) as f32);
                if frame_idx <= 2 && raw_mean < 0.5 {
                    prev_mean = Some(raw_mean);
                    continue;
                }

                // Under MSXU alternating-frame IR illumination, frames strictly alternate between
                // ambient (dark) and IR-illuminated (bright). Drop ambient frames so they never
                // overwrite an illuminated frame in `latest`.
                let metric = if alternating_ir_filter {
                    let is_dark_ambient = match prev_mean {
                        Some(pm) => raw_mean < pm * 0.72 && raw_mean < 28.0,
                        None => raw_mean < 12.0,
                    };
                    prev_mean = Some(raw_mean);
                    if is_dark_ambient {
                        continue;
                    }
                    percentile_span(&hist, samples)
                } else {
                    raw_mean
                };

                if mirror && gamma_boost {
                    let lut = build_gamma_lut(raw_mean);
                    for y in 0..STREAM_HEIGHT {
                        let row = y * STREAM_WIDTH * 3;
                        for x in 0..STREAM_WIDTH {
                            let s = row + x * 3;
                            let d = row + (STREAM_WIDTH - 1 - x) * 3;
                            out[d] = lut[raw[s] as usize];
                            out[d + 1] = lut[raw[s + 1] as usize];
                            out[d + 2] = lut[raw[s + 2] as usize];
                        }
                    }
                } else if mirror {
                    for y in 0..STREAM_HEIGHT {
                        let row = y * STREAM_WIDTH * 3;
                        for x in 0..STREAM_WIDTH {
                            let s = row + x * 3;
                            let d = row + (STREAM_WIDTH - 1 - x) * 3;
                            out[d] = raw[s];
                            out[d + 1] = raw[s + 1];
                            out[d + 2] = raw[s + 2];
                        }
                    }
                } else {
                    out.copy_from_slice(&raw);
                }
                *latest_bg.lock().unwrap() = Some(Frame {
                    rgb: out.clone(),
                    width: STREAM_WIDTH,
                    height: STREAM_HEIGHT,
                    metric,
                    captured_at: Instant::now(),
                });
            }
        });

        let deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < deadline {
            if latest.lock().unwrap().is_some() {
                return Ok(Self {
                    backend,
                    child: Some(child),
                    thread: Some(handle),
                    stop,
                    latest,
                });
            }
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        stop.store(true, Ordering::Release);
        let _ = child.kill();
        let _ = child.wait();
        let _ = handle.join();
        Err(format!("{backend} timed out waiting for frames"))
    }
}

impl RgbSource for LiveRgbStream {
    fn backend_name(&self) -> &'static str {
        self.backend
    }

    fn latest_frame(&self) -> Option<Frame> {
        self.latest.lock().unwrap().clone()
    }
}

impl Drop for LiveRgbStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

/// Standard UVC V4L2 IR camera stream (works with ThinkPad / XiaoXin / Dell / Surface / HP IR webcams).
pub struct UvcIrStream {
    inner: LiveRgbStream,
    sysfs_emitter: Option<String>,
    _msxu_guard: Option<MsxuFaceAuthGuard>,
    msxu_active: bool,
    last_pulse: Instant,
    last_seen: Option<Instant>,
}

impl UvcIrStream {
    pub fn start(device: &str, emitter_sysfs_path: &str) -> Result<Self, String> {
        if !Path::new(device).exists() {
            return Err(format!("V4L2 IR device {device} does not exist"));
        }
        let sysfs_emitter =
            if !emitter_sysfs_path.is_empty() && Path::new(emitter_sysfs_path).exists() {
                Some(emitter_sysfs_path.to_string())
            } else {
                None
            };

        // If no external sysfs IR pulse driver is present, probe and enable standard
        // Microsoft UVC 1.5 Face Authentication alternating-frame IR emitter mode.
        let msxu_guard = if sysfs_emitter.is_none() {
            MsxuFaceAuthGuard::try_enable(device)
        } else {
            None
        };
        let msxu_active = msxu_guard.is_some();

        // Prefer native 640x360 stream (typically 30fps vs 15fps at 360x360) and fall back
        // to generic videoscale negotiation for sensors with other resolutions.
        let native_args: Vec<String> = vec![
            "-q".into(),
            "v4l2src".into(),
            format!("device={device}"),
            "!".into(),
            format!("video/x-raw,width={STREAM_WIDTH},height={STREAM_HEIGHT}"),
            "!".into(),
            "videoconvert".into(),
            "!".into(),
            format!("video/x-raw,format=RGB,width={STREAM_WIDTH},height={STREAM_HEIGHT}"),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ];
        let fallback_args: Vec<String> = vec![
            "-q".into(),
            "v4l2src".into(),
            format!("device={device}"),
            "!".into(),
            "videoconvert".into(),
            "!".into(),
            "videoscale".into(),
            "!".into(),
            format!("video/x-raw,format=RGB,width={STREAM_WIDTH},height={STREAM_HEIGHT}"),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ];

        // Mirror horizontally (without RGB gamma LUT) so IR coordinates align with LiveRgbStream.
        let inner = LiveRgbStream::spawn_gst("uvc_v4l2_ir", &native_args, true, false, msxu_active)
            .or_else(|_| {
                LiveRgbStream::spawn_gst("uvc_v4l2_ir", &fallback_args, true, false, msxu_active)
            })?;

        Ok(Self {
            inner,
            sysfs_emitter,
            _msxu_guard: msxu_guard,
            msxu_active,
            last_pulse: Instant::now() - Duration::from_secs(5),
            last_seen: None,
        })
    }
}

impl IrSource for UvcIrStream {
    fn backend_name(&self) -> &'static str {
        if self.msxu_active {
            "uvc_v4l2_ir_msxu"
        } else {
            "uvc_v4l2_ir"
        }
    }

    fn trigger_emitter_if_ready(&mut self) {
        if let Some(ref path) = self.sysfs_emitter {
            if self.last_pulse.elapsed() >= Duration::from_millis(1050) {
                if let Ok(mut f) = OpenOptions::new().write(true).open(path) {
                    let _ = f.write_all(b"1\n");
                    self.last_pulse = Instant::now();
                }
            }
        }
    }

    fn has_active_emitter(&self) -> bool {
        // Most UVC IR webcams drive their IR LED automatically or via MSXU alternating frames.
        true
    }

    fn min_illuminated_span(&self) -> f32 {
        if self.msxu_active {
            45.0
        } else {
            8.0
        }
    }

    fn read_frame(&mut self, timeout_ms: i32) -> Option<Frame> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(20) as u64);
        while Instant::now() < deadline {
            if let Some(f) = self.inner.latest_frame() {
                if self.last_seen != Some(f.captured_at) {
                    self.last_seen = Some(f.captured_at);
                    return Some(f);
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        None
    }
}

fn percentile_span(hist: &[u32; 256], total: u32) -> f32 {
    if total == 0 {
        return 0.0;
    }
    let lo_target = (total / 50).max(1); // p2
    let hi_target = total.saturating_sub(lo_target); // p98
    let mut acc = 0u32;
    let mut lo = 0u8;
    let mut hi = 255u8;
    let mut got_lo = false;
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if !got_lo && acc >= lo_target {
            lo = v as u8;
            got_lo = true;
        }
        if acc >= hi_target {
            hi = v as u8;
            break;
        }
    }
    (hi as f32) - (lo as f32)
}

fn build_gamma_lut(mean: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    if mean >= 75.0 {
        for i in 0..256 {
            lut[i] = i as u8;
        }
        return lut;
    }
    let gamma = (mean / 85.0).clamp(0.42, 0.88);
    for i in 0..256 {
        lut[i] = (((i as f32 / 255.0).powf(gamma) * 255.0).clamp(0.0, 255.0)) as u8;
    }
    lut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_msxu_faceauth_unit_on_matching_interface() {
        let mut desc = Vec::new();
        // Interface 2 descriptor (9 bytes, bDescriptorType=4, bInterfaceNumber=2)
        desc.extend_from_slice(&[9, 4, 2, 0, 1, 14, 1, 1, 0]);
        // MS_CAMERA_CONTROL_XU (29 bytes, bDescriptorType=36, subtype=6, unit=7, sel 6 bit 0x20)
        desc.extend_from_slice(&[29, 36, 6, 7]);
        desc.extend_from_slice(&MS_CAMERA_CONTROL_XU_GUID);
        desc.extend_from_slice(&[4, 1, 2, 4, 0x26, 0x01, 0x00, 0x00, 0]);

        assert_eq!(parse_msxu_faceauth_unit(&desc, 2), Some(7));
        assert_eq!(parse_msxu_faceauth_unit(&desc, 0), None);
    }

    #[test]
    fn computes_percentile_span() {
        let mut hist = [0u32; 256];
        hist[10] = 50;
        hist[220] = 50;
        assert_eq!(percentile_span(&hist, 100), 210.0);
    }
}

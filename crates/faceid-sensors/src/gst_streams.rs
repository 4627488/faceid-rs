//! Standard Linux UVC V4L2 (IR & RGB) and libcamera RGB streaming backends
//! using GStreamer (`gst-launch-1.0`) for broad format compatibility (GRAY8/GRAY16/YUYV/MJPG/MIPI).

use std::fs::OpenOptions;
use std::io::{Read, Write};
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

pub struct LiveRgbStream {
    backend: &'static str,
    child: Option<Child>,
    thread: Option<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Frame>>>,
}

impl LiveRgbStream {
    pub fn start_pipewire(target_object: &str, runtime_dir: &str) -> Result<Self, String> {
        let mut args: Vec<String> = vec!["-q".into(), "pipewiresrc".into()];
        if !target_object.is_empty() {
            args.push(format!("target-object={target_object}"));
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
        Self::spawn_gst_with_env("pipewire_rgb", &args, true, runtime_dir)
    }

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
        Self::spawn_gst("libcamera_rgb", &args, true)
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
        Self::spawn_gst("uvc_v4l2_rgb", &args, true)
    }

    fn spawn_gst(backend: &'static str, args: &[String], mirror_and_gamma: bool) -> Result<Self, String> {
        Self::spawn_gst_with_env(backend, args, mirror_and_gamma, "/tmp")
    }

    fn spawn_gst_with_env(
        backend: &'static str,
        args: &[String],
        mirror_and_gamma: bool,
        xdg_runtime_dir: &str,
    ) -> Result<Self, String> {
        let gst_cache = if Path::new("/var/cache/faceid-npu").exists() {
            "/var/cache/faceid-npu"
        } else {
            "/tmp"
        };
        let mut child = Command::new("/usr/bin/gst-launch-1.0")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("PATH", "/usr/bin:/usr/local/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", "/tmp")
            .env("XDG_CACHE_HOME", gst_cache)
            .env("XDG_RUNTIME_DIR", xdg_runtime_dir)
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
            while !stop_bg.load(Ordering::Acquire) {
                if stdout.read_exact(&mut raw).is_err() {
                    break;
                }
                frame_idx += 1;
                let mut sum: u64 = 0;
                for &b in raw.iter().step_by(19) {
                    sum += b as u64;
                }
                let raw_mean = (sum as f32) / ((raw.len() / 19).max(1) as f32);
                if frame_idx <= 2 && raw_mean < 0.5 {
                    continue;
                }
                if mirror_and_gamma {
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
                } else {
                    out.copy_from_slice(&raw);
                }
                *latest_bg.lock().unwrap() = Some(Frame {
                    rgb: out.clone(),
                    width: STREAM_WIDTH,
                    height: STREAM_HEIGHT,
                    metric: raw_mean,
                    captured_at: Instant::now(),
                });
            }
        });

        let deadline = Instant::now() + Duration::from_millis(2200);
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

/// Standard UVC V4L2 IR camera stream (works with ThinkPad / Dell / Surface / HP IR webcams).
pub struct UvcIrStream {
    inner: LiveRgbStream,
    sysfs_emitter: Option<String>,
    last_pulse: Instant,
    last_seen: Option<Instant>,
}

impl UvcIrStream {
    pub fn start(device: &str, emitter_sysfs_path: &str) -> Result<Self, String> {
        if !Path::new(device).exists() {
            return Err(format!("V4L2 IR device {device} does not exist"));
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
        let inner = LiveRgbStream::spawn_gst("uvc_v4l2_ir", &args, false)?;
        let sysfs_emitter = if !emitter_sysfs_path.is_empty() && Path::new(emitter_sysfs_path).exists() {
            Some(emitter_sysfs_path.to_string())
        } else {
            None
        };
        Ok(Self {
            inner,
            sysfs_emitter,
            last_pulse: Instant::now() - Duration::from_secs(5),
            last_seen: None,
        })
    }
}

impl IrSource for UvcIrStream {
    fn backend_name(&self) -> &'static str {
        "uvc_v4l2_ir"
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
        // Most UVC IR webcams drive their IR LED automatically when streaming.
        true
    }

    fn min_illuminated_span(&self) -> f32 {
        8.0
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

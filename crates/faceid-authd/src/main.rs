//! Pure-Rust, zero-Python, multi-user Linux biometric authentication daemon & CLI (`faceid-authd`).
//!
//! Run `faceid-authd serve` under `systemd` socket activation (`Accept=no`, `faceid-auth.service`)
//! to keep Intel NPU models warm across unlocks, or run without arguments for `Accept=yes` sockets.
//! CLI subcommands: `detect`, `enroll`, `test`, `probe`, `revoke`, `status`.

mod meta_history;

use std::ffi::{c_int, c_uint, c_void};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use faceid_core::biohash::{
    BioHash, compute_biohash, max_biohash_similarity, zeroize_f32, zeroize_u64,
};
use faceid_core::config::{Config, DEFAULT_CONFIG_PATH};
use faceid_core::profile::ProfileBank;
use faceid_onnx::{EMBEDDING_DIM, FaceDetection, FacePipeline, NpuAuthEngine, has_compiled_npu_support};
use faceid_sensors::{detect::detect_hardware, open_ir_source, open_rgb_source, open_rgb_source_for_uid};
use faceid_vault::{TemplateVault, has_tpm2, open_vault, validate_username};

const SOL_SOCKET: c_int = 1;
const SO_PEERCRED: c_int = 17;
const MSG_PEEK: c_int = 0x02;
const MSG_DONTWAIT: c_int = 0x40;
const LOCK_EX: c_int = 2;
const LOCK_NB: c_int = 4;
const O_NOFOLLOW: c_int = 0o400000;
const O_CLOEXEC: c_int = 0o2000000;
const EAGAIN: c_int = 11;

#[repr(C)]
struct UCred {
    pid: i32,
    uid: u32,
    gid: u32,
}

unsafe extern "C" {
    fn dup(oldfd: c_int) -> c_int;
    fn getsockopt(
        sockfd: c_int,
        level: c_int,
        optname: c_int,
        optval: *mut c_void,
        optlen: *mut c_uint,
    ) -> c_int;
    fn recv(sockfd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize;
    fn flock(fd: c_int, operation: c_int) -> c_int;
    fn __errno_location() -> *mut c_int;
}

fn peer_uid(fd: RawFd) -> Result<u32, String> {
    let mut cred = UCred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut len = std::mem::size_of::<UCred>() as c_uint;
    let rc = unsafe {
        getsockopt(
            fd,
            SOL_SOCKET,
            SO_PEERCRED,
            (&mut cred as *mut UCred).cast::<c_void>(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err("getsockopt(SO_PEERCRED) failed".to_string());
    }
    Ok(cred.uid)
}

fn lookup_user_uid(username: &str) -> Option<u32> {
    let content = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in content.lines() {
        let mut parts = line.split(':');
        let name = parts.next()?;
        let _pw = parts.next()?;
        let uid_str = parts.next()?;
        if name == username {
            return uid_str.parse::<u32>().ok();
        }
    }
    None
}

fn still_connected(fd: RawFd) -> bool {
    let mut b: u8 = 0;
    let rc = unsafe { recv(fd, (&mut b as *mut u8).cast::<c_void>(), 1, MSG_PEEK | MSG_DONTWAIT) };
    if rc < 0 {
        return unsafe { *__errno_location() } == EAGAIN;
    }
    false
}

fn acquire_camera_lock(lock_path: &str) -> Result<File, String> {
    if let Some(parent) = Path::new(lock_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW | O_CLOEXEC)
        .open(lock_path)
        .map_err(|e| format!("lock open failed: {e}"))?;
    if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
        return Err("camera already busy".to_string());
    }
    Ok(file)
}

fn writable_npu_cache_dir(preferred: &str) -> Option<String> {
    let mut candidates = vec![preferred.to_string()];
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            candidates.push(format!("{home}/.cache/faceid-npu"));
        }
    }
    candidates.push("/tmp/faceid-npu-cache".to_string());
    for dir in candidates {
        if std::fs::create_dir_all(&dir).is_ok() {
            let probe = Path::new(&dir).join(".write_probe");
            if OpenOptions::new().write(true).create(true).truncate(true).open(&probe).is_ok() {
                let _ = std::fs::remove_file(&probe);
                return Some(dir);
            }
        }
    }
    None
}

struct WarmEngines {
    pipe: FacePipeline,
    npu: Option<NpuAuthEngine>,
}

impl WarmEngines {
    fn load(cfg: &Config) -> Result<Self, String> {
        let dir = cfg.models_dir.trim_end_matches('/');
        let det_candidate = format!("{dir}/{}", cfg.detector_model);
        let det = if Path::new(&det_candidate).exists() {
            det_candidate
        } else {
            format!("{dir}/det_500m.onnx")
        };

        let rec_candidate = format!("{dir}/{}", cfg.recognizer_model);
        let mbf_path = format!("{dir}/w600k_mbf.onnx");
        let cpu_rec = if Path::new(&mbf_path).exists() {
            mbf_path
        } else {
            rec_candidate.clone()
        };
        let pipe = FacePipeline::load(&det, &cpu_rec)?;

        let use_npu_rec = cfg.recognizer_model != "w600k_mbf.onnx";
        let lmk_file = if cfg.attention_model == "disabled" {
            "2d106det.onnx"
        } else {
            cfg.attention_model.as_str()
        };
        let liv_file = if cfg.liveness_model == "disabled" {
            "minifasnet_v2.onnx"
        } else {
            cfg.liveness_model.as_str()
        };
        let lmk = format!("{dir}/{lmk_file}");
        let liv = format!("{dir}/{liv_file}");

        let npu = if cfg.npu_enabled
            && use_npu_rec
            && has_compiled_npu_support()
            && Path::new(&rec_candidate).exists()
            && Path::new(&lmk).exists()
            && Path::new(&liv).exists()
        {
            let cache_dir = writable_npu_cache_dir(&cfg.npu_cache_dir)
                .unwrap_or_else(|| "/tmp/faceid-npu-cache".to_string());
            match NpuAuthEngine::load(&rec_candidate, &lmk, &liv, &cache_dir) {
                Ok(e) => Some(e),
                Err(err) => {
                    eprintln!("faceid-authd: NPU engine unavailable ({err}), falling back to CPU recognizer");
                    None
                }
            }
        } else {
            None
        };

        Ok(Self { pipe, npu })
    }

    fn detect_and_encode_best(
        &mut self,
        rgb: &[u8],
        w: usize,
        h: usize,
        det_thresh: f32,
    ) -> Result<Option<(FaceDetection, (f64, f64), [f32; EMBEDDING_DIM])>, String> {
        if let Some(ref mut npu) = self.npu {
            let Some((det, center, mut nchw)) =
                self.pipe.detect_and_align_nchw(rgb, w, h, det_thresh)?
            else {
                return Ok(None);
            };
            let emb = npu.encode_r50(&mut nchw)?;
            Ok(Some((det, center, emb)))
        } else {
            let Some(res) = self.pipe.detect_and_encode(rgb, w, h, det_thresh)? else {
                return Ok(None);
            };
            Ok(Some((res.det, res.center_norm, res.embedding)))
        }
    }
}

struct VerifyOutcome {
    passed: bool,
    ir_sim: f32,
    rgb_sim: f32,
    ear: f32,
    liveness: f32,
    skew_ms: f64,
    mode: &'static str,
    learned: bool,
}

const STAGE_PATH: &str = "/run/faceid-rs/stage";

fn write_stage(stage: &str) {
    if let Some(parent) = Path::new(STAGE_PATH).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = format!("{STAGE_PATH}.tmp");
    if std::fs::write(&tmp, stage).is_ok() {
        let _ = Command::new("/usr/bin/chmod").args(["0644", &tmp]).status();
        let _ = std::fs::rename(&tmp, STAGE_PATH);
    }
}

fn verify_user(
    cfg: &Config,
    engines: &mut WarmEngines,
    vault: &dyn TemplateVault,
    username: &str,
    bank: &mut ProfileBank,
    allow_adaptive_save: bool,
    stop: &AtomicBool,
) -> Result<VerifyOutcome, String> {
    let ir_anchor_hashes: Vec<BioHash> = bank.ir_anchor.iter().map(|(_, h)| *h).collect();
    let rgb_anchor_hashes: Vec<BioHash> = bank.rgb_anchor.iter().map(|(_, h)| *h).collect();
    let ir_adapt_hashes: Vec<BioHash> = bank.ir_adaptive.iter().map(|(_, h)| *h).collect();
    let rgb_adapt_hashes: Vec<BioHash> = bank.rgb_adaptive.iter().map(|(_, h)| *h).collect();

    // Open RGB (PipeWire/libcamera) and IR (HM1092/UVC) concurrently in parallel threads
    // to cut sensor cold-start latency roughly in half.
    let t_prep = Instant::now();
    let target_uid = lookup_user_uid(username);
    let need_rgb = !rgb_anchor_hashes.is_empty();
    let need_ir = !ir_anchor_hashes.is_empty();

    let (rgb_src, ir_res) = thread::scope(|s| {
        let rgb_handle = s.spawn(|| {
            if need_rgb {
                open_rgb_source_for_uid(cfg, target_uid).ok().flatten()
            } else {
                None
            }
        });
        let ir_handle = s.spawn(|| -> Result<Option<Box<dyn faceid_sensors::IrSource>>, String> {
            if !need_ir {
                return Ok(None);
            }
            // Brief 120ms head start for PipeWire/IPU6 RGB CSI2 link before configuring IR CSI2
            if need_rgb {
                thread::sleep(Duration::from_millis(120));
            }
            let mut ir = open_ir_source(cfg)?;
            if let Some(ref mut cam) = ir {
                let _ = cam.read_frame(250);
            }
            Ok(ir)
        });
        let rgb = rgb_handle.join().unwrap_or(None);
        let ir = ir_handle.join().unwrap_or_else(|_| Err("IR init thread panicked".to_string()));
        (rgb, ir)
    });

    if stop.load(Ordering::Acquire) {
        return Ok(VerifyOutcome {
            passed: false,
            ir_sim: -1.0,
            rgb_sim: -1.0,
            ear: -1.0,
            liveness: -1.0,
            skew_ms: 0.0,
            mode: "cancelled",
            learned: false,
        });
    }
    let mut ir_src = ir_res?;
    if ir_src.is_none() && rgb_src.is_none() {
        return Err("no usable IR or RGB sensor available".to_string());
    }

    write_stage("scanning");
    eprintln!(
        "faceid-authd: sensors ready in {:.2}s (rgb={} ir={})",
        t_prep.elapsed().as_secs_f64(),
        rgb_src.as_ref().map(|s| s.backend_name()).unwrap_or("none"),
        ir_src.as_ref().map(|s| s.backend_name()).unwrap_or("none")
    );

    let use_npu = engines.npu.is_some();
    let deadline = Instant::now() + Duration::from_secs(cfg.face_timeout_secs);
    let mut paired_hits = 0u32;
    let mut dark_ir_hits = 0u32;
    let mut single_hits = 0u32;
    let mut best_ir = -1.0f32;
    let mut best_rgb = -1.0f32;
    let mut last_ear = -1.0f32;
    let mut last_live = -1.0f32;
    let mut last_skew = 0.0f64;

    while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
        if let Some(ref mut ir) = ir_src {
            ir.trigger_emitter_if_ready();
            let Some(ir_frame) = ir.read_frame(250) else {
                continue;
            };
            if ir.has_active_emitter() && ir_frame.metric < ir.min_illuminated_span() {
                continue;
            }
            let Some((ir_det, ir_center, mut ir_emb)) = engines.detect_and_encode_best(
                &ir_frame.rgb,
                ir_frame.width,
                ir_frame.height,
                0.55,
            )?
            else {
                paired_hits = 0;
                dark_ir_hits = 0;
                continue;
            };

            // Layer 4: Attention-Aware (eyes open + looking at screen) on NPU
            if cfg.attention_enabled && cfg.attention_model != "disabled" {
                if let Some(ref mut npu) = engines.npu {
                    if let Ok(att) = npu.check_attention(
                        &ir_frame.rgb,
                        ir_frame.width,
                        ir_frame.height,
                        [ir_det.x1, ir_det.y1, ir_det.x2, ir_det.y2],
                        &ir_det.kps,
                    ) {
                        last_ear = att.ear;
                        if att.ear < cfg.attention_ear_min
                            || att.yaw > cfg.attention_yaw_max
                        {
                            zeroize_f32(&mut ir_emb);
                            paired_hits = 0;
                            dark_ir_hits = 0;
                            continue;
                        }
                    }
                }
            }

            let mut ir_hash = compute_biohash(&ir_emb, &bank.salt);
            zeroize_f32(&mut ir_emb);

            let ir_anchor_sim = max_biohash_similarity(&ir_anchor_hashes, &ir_hash);
            let ir_adapt_sim = if ir_adapt_hashes.is_empty() {
                -1.0
            } else {
                max_biohash_similarity(&ir_adapt_hashes, &ir_hash)
            };
            let ir_sim = ir_anchor_sim.max(ir_adapt_sim);
            best_ir = best_ir.max(ir_sim);

            if ir_sim < cfg.ir_threshold || ir_anchor_sim < cfg.adaptive_anchor_floor {
                zeroize_u64(&mut ir_hash);
                paired_hits = 0;
                dark_ir_hits = 0;
                continue;
            }

            if let Some(ref rgb) = rgb_src {
                let Some(rgb_frame) = rgb.latest_frame() else {
                    zeroize_u64(&mut ir_hash);
                    continue;
                };
                let skew_ms = if ir_frame.captured_at >= rgb_frame.captured_at {
                    ir_frame
                        .captured_at
                        .duration_since(rgb_frame.captured_at)
                        .as_secs_f64()
                        * 1000.0
                } else {
                    rgb_frame
                        .captured_at
                        .duration_since(ir_frame.captured_at)
                        .as_secs_f64()
                        * 1000.0
                };
                if skew_ms > cfg.max_pair_skew_ms {
                    zeroize_u64(&mut ir_hash);
                    continue;
                }
                last_skew = skew_ms;

                let rgb_det_thresh = if rgb_frame.metric < 30.0 { 0.45 } else { 0.55 };
                if let Some((rgb_det, rgb_center, mut rgb_emb)) = engines.detect_and_encode_best(
                    &rgb_frame.rgb,
                    rgb_frame.width,
                    rgb_frame.height,
                    rgb_det_thresh,
                )? {
                    // Layer 5: RGB Anti-Spoofing (MiniFASNetV2) on NPU
                    if cfg.liveness_enabled && cfg.liveness_model != "disabled" {
                        if let Some(ref mut npu) = engines.npu {
                            if let Ok(liv) = npu.check_liveness_rgb(
                                &rgb_frame.rgb,
                                rgb_frame.width,
                                rgb_frame.height,
                                [rgb_det.x1, rgb_det.y1, rgb_det.x2, rgb_det.y2],
                            ) {
                                last_live = liv.prob_real;
                                if liv.prob_real < cfg.liveness_min_prob {
                                    zeroize_f32(&mut rgb_emb);
                                    zeroize_u64(&mut ir_hash);
                                    paired_hits = 0;
                                    dark_ir_hits = 0;
                                    continue;
                                }
                            }
                        }
                    }

                    let mut rgb_hash = compute_biohash(&rgb_emb, &bank.salt);
                    zeroize_f32(&mut rgb_emb);

                    let rgb_anchor_sim = max_biohash_similarity(&rgb_anchor_hashes, &rgb_hash);
                    let rgb_adapt_sim = if rgb_adapt_hashes.is_empty() {
                        -1.0
                    } else {
                        max_biohash_similarity(&rgb_adapt_hashes, &rgb_hash)
                    };
                    let rgb_sim = rgb_anchor_sim.max(rgb_adapt_sim);
                    best_rgb = best_rgb.max(rgb_sim);

                    let dx = (ir_center.0 - rgb_center.0).abs();
                    let dy = (ir_center.1 - rgb_center.1).abs();

                    if rgb_sim >= cfg.rgb_threshold
                        && rgb_anchor_sim >= cfg.adaptive_anchor_floor
                        && dx < cfg.max_spatial_delta
                        && dy < cfg.max_spatial_delta
                    {
                        paired_hits += 1;
                        if paired_hits >= 2 {
                            let now = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            let learned = if allow_adaptive_save
                                && bank.try_adaptive_update(
                                    cfg,
                                    &ir_hash,
                                    &rgb_hash,
                                    ir_anchor_sim,
                                    rgb_anchor_sim,
                                    ir_sim,
                                    rgb_sim,
                                    now,
                                ) {
                                if vault.save(username, bank).is_ok() {
                                    meta_history::write_user_meta(&cfg.vault_dir, username, bank);
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                            zeroize_u64(&mut ir_hash);
                            zeroize_u64(&mut rgb_hash);
                            return Ok(VerifyOutcome {
                                passed: true,
                                ir_sim: best_ir,
                                rgb_sim: best_rgb,
                                ear: last_ear,
                                liveness: last_live,
                                skew_ms: last_skew,
                                mode: if use_npu {
                                    "npu_r50_ir_rgb_liveness_attention"
                                } else {
                                    "simultaneous_ir_rgb_biohash"
                                },
                                learned,
                            });
                        }
                        zeroize_u64(&mut ir_hash);
                        zeroize_u64(&mut rgb_hash);
                        continue;
                    } else {
                        zeroize_u64(&mut ir_hash);
                        zeroize_u64(&mut rgb_hash);
                        paired_hits = 0;
                        dark_ir_hits = 0;
                        continue;
                    }
                }

                zeroize_u64(&mut ir_hash);
                paired_hits = 0;
                if cfg.dark_fallback_enabled
                    && ir.has_active_emitter()
                    && rgb_frame.metric < cfg.dark_rgb_mean_threshold
                    && ir_sim >= cfg.dark_ir_threshold
                    && ir_anchor_sim >= cfg.adaptive_anchor_floor
                {
                    dark_ir_hits += 1;
                    if dark_ir_hits >= 2 {
                        return Ok(VerifyOutcome {
                            passed: true,
                            ir_sim: best_ir,
                            rgb_sim: best_rgb,
                            ear: last_ear,
                            liveness: last_live,
                            skew_ms: last_skew,
                            mode: if use_npu {
                                "npu_r50_dark_active_ir_attention"
                            } else {
                                "dark_active_ir_biohash"
                            },
                            learned: false,
                        });
                    }
                } else {
                    dark_ir_hits = 0;
                }
            } else {
                zeroize_u64(&mut ir_hash);
                single_hits += 1;
                if single_hits >= 2 {
                    return Ok(VerifyOutcome {
                        passed: true,
                        ir_sim: best_ir,
                        rgb_sim: -1.0,
                        ear: last_ear,
                        liveness: -1.0,
                        skew_ms: 0.0,
                        mode: if use_npu { "npu_r50_ir_only_attention" } else { "ir_only_biohash" },
                        learned: false,
                    });
                }
            }
        } else if let Some(ref rgb) = rgb_src {
            let Some(rgb_frame) = rgb.latest_frame() else {
                thread::sleep(Duration::from_millis(25));
                continue;
            };
            if let Some((rgb_det, _, mut rgb_emb)) = engines.detect_and_encode_best(
                &rgb_frame.rgb,
                rgb_frame.width,
                rgb_frame.height,
                0.55,
            )? {
                if cfg.attention_enabled && cfg.attention_model != "disabled" {
                    if let Some(ref mut npu) = engines.npu {
                        if let Ok(att) = npu.check_attention(
                            &rgb_frame.rgb,
                            rgb_frame.width,
                            rgb_frame.height,
                            [rgb_det.x1, rgb_det.y1, rgb_det.x2, rgb_det.y2],
                            &rgb_det.kps,
                        ) {
                            last_ear = att.ear;
                            if att.ear < cfg.attention_ear_min
                                || att.yaw > cfg.attention_yaw_max
                            {
                                zeroize_f32(&mut rgb_emb);
                                single_hits = 0;
                                thread::sleep(Duration::from_millis(40));
                                continue;
                            }
                        }
                    }
                }
                if cfg.liveness_enabled && cfg.liveness_model != "disabled" {
                    if let Some(ref mut npu) = engines.npu {
                        if let Ok(liv) = npu.check_liveness_rgb(
                            &rgb_frame.rgb,
                            rgb_frame.width,
                            rgb_frame.height,
                            [rgb_det.x1, rgb_det.y1, rgb_det.x2, rgb_det.y2],
                        ) {
                            last_live = liv.prob_real;
                            if liv.prob_real < cfg.liveness_min_prob {
                                zeroize_f32(&mut rgb_emb);
                                single_hits = 0;
                                thread::sleep(Duration::from_millis(40));
                                continue;
                            }
                        }
                    }
                }

                let mut rgb_hash = compute_biohash(&rgb_emb, &bank.salt);
                zeroize_f32(&mut rgb_emb);
                let rgb_anchor_sim = max_biohash_similarity(&rgb_anchor_hashes, &rgb_hash);
                let rgb_adapt_sim = if rgb_adapt_hashes.is_empty() {
                    -1.0
                } else {
                    max_biohash_similarity(&rgb_adapt_hashes, &rgb_hash)
                };
                let rgb_sim = rgb_anchor_sim.max(rgb_adapt_sim);
                best_rgb = best_rgb.max(rgb_sim);
                zeroize_u64(&mut rgb_hash);
                if rgb_sim >= cfg.rgb_threshold && rgb_anchor_sim >= cfg.adaptive_anchor_floor {
                    single_hits += 1;
                    if single_hits >= 2 {
                        return Ok(VerifyOutcome {
                            passed: true,
                            ir_sim: -1.0,
                            rgb_sim: best_rgb,
                            ear: last_ear,
                            liveness: last_live,
                            skew_ms: 0.0,
                            mode: if use_npu {
                                "npu_r50_rgb_liveness_attention"
                            } else {
                                "rgb_only_biohash"
                            },
                            learned: false,
                        });
                    }
                } else {
                    single_hits = 0;
                }
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    Ok(VerifyOutcome {
        passed: false,
        ir_sim: best_ir,
        rgb_sim: best_rgb,
        ear: last_ear,
        liveness: last_live,
        skew_ms: last_skew,
        mode: "no_match",
        learned: false,
    })
}

fn run_fingerprint_branch(
    username: String,
    stop: Arc<AtomicBool>,
    winner: Arc<Mutex<Option<String>>>,
) {
    for _ in 0..3 {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let mut child = match Command::new("/usr/bin/fprintd-verify")
            .arg(&username)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("LANG", "C.UTF-8")
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return,
        };

        let pid = child.id();
        let stop_wd = Arc::clone(&stop);
        let done_fp = Arc::new(AtomicBool::new(false));
        let done_wd = Arc::clone(&done_fp);
        let wd = thread::spawn(move || {
            while !done_wd.load(Ordering::Acquire) {
                if stop_wd.load(Ordering::Acquire) {
                    let _ = Command::new("/usr/bin/kill")
                        .args(["-15", &pid.to_string()])
                        .status();
                    break;
                }
                thread::sleep(Duration::from_millis(60));
            }
        });

        let mut matched = false;
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.contains("verify-match") {
                    matched = true;
                    break;
                }
                if line.contains("verify-no-match") || line.contains("verify-unknown-error") {
                    break;
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
            }
        }

        done_fp.store(true, Ordering::Release);
        let _ = child.kill();
        let _ = child.wait();
        let _ = wd.join();

        if matched {
            let mut w = winner.lock().unwrap();
            if w.is_none() {
                *w = Some("fingerprint".to_string());
            }
            stop.store(true, Ordering::Release);
            return;
        }
    }
}

struct EngineCache {
    inner: Option<WarmEngines>,
    last_used: Instant,
    pinned_by_lock: bool,
}

impl EngineCache {
    fn new(initial: Option<WarmEngines>) -> Self {
        Self {
            inner: initial,
            last_used: Instant::now(),
            pinned_by_lock: false,
        }
    }

    fn ensure_loaded(&mut self, cfg: &Config) -> Result<&mut WarmEngines, String> {
        self.last_used = Instant::now();
        if self.inner.is_none() {
            let t0 = Instant::now();
            let eng = WarmEngines::load(cfg)?;
            let has_npu = eng.npu.is_some();
            eprintln!(
                "faceid-authd: loaded models in {:.2}s (npu_5layer={has_npu})",
                t0.elapsed().as_secs_f64()
            );
            self.inner = Some(eng);
        }
        Ok(self.inner.as_mut().unwrap())
    }

    fn unload(&mut self, reason: &str) {
        self.pinned_by_lock = false;
        if self.inner.take().is_some() {
            eprintln!("faceid-authd: unloaded NPU/ONNX models ({reason})");
        }
    }
}

fn run_oneshot_socket_daemon(cfg: Config) {
    let dup_fd = unsafe { dup(0) };
    if dup_fd < 0 {
        std::process::exit(1);
    }
    let engines = Arc::new(Mutex::new(EngineCache::new(None)));
    let mut stream = unsafe { UnixStream::from_raw_fd(dup_fd) };
    let ok = handle_socket_client(
        &cfg,
        &engines,
        stream.try_clone().unwrap_or_else(|_| std::process::exit(1)),
    );
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = stream.write_all(if ok { b"OK\n" } else { b"FAIL\n" });
    let _ = stream.flush();
}

/// Persistent socket-activated daemon (`Accept=no`, `LISTEN_FDS=1` on fd 3).
/// Supports on-lock `PRELOAD`, on-unlock `UNLOAD`, and idle auto-unload to minimize RAM/NPU usage.
fn run_persistent_daemon(cfg: Config) -> Result<(), String> {
    let initial = if cfg.preload_on_startup {
        let t0 = Instant::now();
        let eng = WarmEngines::load(&cfg)?;
        eprintln!(
            "faceid-authd: preloaded on startup in {:.2}s (npu_5layer={})",
            t0.elapsed().as_secs_f64(),
            eng.npu.is_some()
        );
        Some(eng)
    } else {
        eprintln!(
            "faceid-authd: persistent daemon ready (on-lock preload mode, idle_unload={}s)",
            cfg.idle_unload_secs
        );
        None
    };

    let engines = Arc::new(Mutex::new(EngineCache::new(initial)));

    if cfg.idle_unload_secs > 0 {
        let eng_reaper = Arc::clone(&engines);
        let idle_limit = Duration::from_secs(cfg.idle_unload_secs);
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(10));
            if let Ok(mut guard) = eng_reaper.try_lock() {
                if guard.inner.is_some()
                    && !guard.pinned_by_lock
                    && guard.last_used.elapsed() >= idle_limit
                {
                    guard.unload("idle timeout");
                }
            }
        });
    }

    let listener = if std::env::var("LISTEN_FDS")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0)
        >= 1
    {
        unsafe { UnixListener::from_raw_fd(3) }
    } else {
        if let Some(parent) = Path::new(&cfg.socket_path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&cfg.socket_path);
        UnixListener::bind(&cfg.socket_path)
            .map_err(|e| format!("failed to bind {}: {e}", cfg.socket_path))?
    };

    for conn in listener.incoming() {
        let Ok(mut stream) = conn else { continue };
        let ok = match stream.try_clone() {
            Ok(cloned) => handle_socket_client(&cfg, &engines, cloned),
            Err(_) => false,
        };
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let _ = stream.write_all(if ok { b"OK\n" } else { b"FAIL\n" });
        let _ = stream.flush();
    }
    Ok(())
}

fn handle_socket_client(
    cfg: &Config,
    engines: &Arc<Mutex<EngineCache>>,
    mut stream: UnixStream,
) -> bool {
    let fd = stream.as_raw_fd();
    let caller_uid = match peer_uid(fd) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("faceid-authd: {e}");
            return false;
        }
    };

    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut req = [0u8; 96];
    let mut got = 0usize;
    while got < req.len() {
        match stream.read(&mut req[got..got + 1]) {
            Ok(0) => return false,
            Ok(1) => {
                got += 1;
                if req[got - 1] == b'\n' {
                    break;
                }
            }
            _ => return false,
        }
    }
    let line = match std::str::from_utf8(&req[..got]) {
        Ok(s) => s.trim(),
        Err(_) => return false,
    };

    if line == "PRELOAD" {
        let mut cache = engines.lock().unwrap();
        cache.pinned_by_lock = true;
        return match cache.ensure_loaded(cfg) {
            Ok(_) => true,
            Err(e) => {
                cache.pinned_by_lock = false;
                eprintln!("faceid-authd: preload failed: {e}");
                false
            }
        };
    }
    if line == "UNLOAD" {
        let mut cache = engines.lock().unwrap();
        cache.unload("client request");
        return true;
    }

    let (face_only, username) = match line.split_once(' ') {
        Some(("FACEv2", u)) => (true, u.to_string()),
        Some(("AUTHv2", u)) => (false, u.to_string()),
        _ => return false,
    };
    if validate_username(&username).is_err() {
        return false;
    }

    if caller_uid != 0 {
        match lookup_user_uid(&username) {
            Some(target_uid) if target_uid == caller_uid => {}
            _ => {
                eprintln!("faceid-authd: rejected peer uid={caller_uid} for user={username}");
                return false;
            }
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let winner: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let t_fp = if face_only {
        None
    } else {
        let s = Arc::clone(&stop);
        let w = Arc::clone(&winner);
        let u = username.clone();
        Some(thread::spawn(move || run_fingerprint_branch(u, s, w)))
    };

    let cfg_face = cfg.clone();
    let user_face = username.clone();
    let eng_face = Arc::clone(engines);
    let t_face = {
        let s = Arc::clone(&stop);
        let w = Arc::clone(&winner);
        thread::spawn(move || {
            write_stage("preparing");
            let vault = open_vault(&cfg_face);
            let mut bank = match vault.load(&user_face, true) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("faceid-authd: vault load failed for {user_face}: {e}");
                    return;
                }
            };
            let Ok(_lock) = acquire_camera_lock(&cfg_face.lock_path) else {
                return;
            };
            let mut cache = eng_face.lock().unwrap();
            let eng = match cache.ensure_loaded(&cfg_face) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("faceid-authd: model load failed: {e}");
                    return;
                }
            };
            match verify_user(&cfg_face, eng, vault.as_ref(), &user_face, &mut bank, true, &s) {
                Ok(out) if out.passed => {
                    meta_history::append_history(
                        &cfg_face.vault_dir,
                        &user_face,
                        true,
                        out.mode,
                        out.ir_sim,
                        out.rgb_sim,
                        out.ear,
                        out.liveness,
                        out.skew_ms,
                        out.learned,
                    );
                    let mut guard = w.lock().unwrap();
                    if guard.is_none() {
                        *guard = Some(format!(
                            "{}(IR_bh={:.3},RGB_bh={:.3},EAR={:.2},live={:.2},skew={:.0}ms,learned={})",
                            out.mode, out.ir_sim, out.rgb_sim, out.ear, out.liveness, out.skew_ms, out.learned
                        ));
                    }
                    s.store(true, Ordering::Release);
                }
                Ok(out) => {
                    meta_history::append_history(
                        &cfg_face.vault_dir,
                        &user_face,
                        false,
                        out.mode,
                        out.ir_sim,
                        out.rgb_sim,
                        out.ear,
                        out.liveness,
                        out.skew_ms,
                        false,
                    );
                    eprintln!(
                        "faceid-authd: face not matched for {user_face} (IR_bh={:.3}, RGB_bh={:.3}, EAR={:.2}, live={:.2})",
                        out.ir_sim, out.rgb_sim, out.ear, out.liveness
                    );
                }
                Err(e) => eprintln!("faceid-authd: face error: {e}"),
            }
            cache.last_used = Instant::now();
        })
    };

    let timeout_secs = if face_only {
        cfg.face_timeout_secs + 2
    } else {
        cfg.total_timeout_secs
    };
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    while Instant::now() < deadline && !stop.load(Ordering::Acquire) {
        if !still_connected(fd) {
            stop.store(true, Ordering::Release);
            break;
        }
        let fp_done = t_fp.as_ref().map(|h| h.is_finished()).unwrap_or(true);
        if t_face.is_finished() && fp_done {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    stop.store(true, Ordering::Release);
    let _ = t_face.join();
    if let Some(h) = t_fp {
        let _ = h.join();
    }

    let method = winner.lock().unwrap().clone();
    let ok = method.is_some() && still_connected(fd);
    if ok {
        write_stage("verified");
        eprintln!("faceid-authd: UNLOCKED {username} via {}", method.unwrap());
        if cfg.idle_unload_secs > 0 {
            if let Ok(mut cache) = engines.lock() {
                cache.unload("unlocked");
            }
        }
    } else {
        write_stage("idle");
        eprintln!("faceid-authd: ENDED without match for {username}");
    }
    ok
}

fn cli_detect() {
    let r = detect_hardware();
    println!("=== faceid-rs Hardware Detection ===");
    println!("TPM 2.0 (systemd-creds): {}", if r.has_tpm2 { "YES" } else { "NO (will fallback to host key)" });
    println!("Intel NPU (/dev/accel0): {}", if Path::new("/dev/accel/accel0").exists() { "DETECTED" } else { "not found" });
    println!("OpenVINO NPU compiled:   {}", if has_compiled_npu_support() { "YES" } else { "NO" });
    println!("Intel IPU6 HM1092 IR:    {}", if r.has_hm1092_ipu { "DETECTED" } else { "not found" });
    println!("DIOO5644 IR Emitter:     {}", if r.has_dio5644_emitter { "DETECTED" } else { "not found" });
    println!("V4L2 devices:");
    for (dev, name) in &r.v4l2_devices {
        println!("  {dev}: {name}");
    }
    if !r.libcamera_cameras.is_empty() {
        println!("libcamera devices:");
        for c in &r.libcamera_cameras {
            println!("  {c}");
        }
    }
}

const REGION_NAMES: [&str; 5] = ["center", "left", "right", "up", "down"];
const TARGET_FRAMES_PER_REGION: usize = 5;

/// Classify current head pose into 1 of 5 continuous 3D manifold regions (Center / Left / Right / Up / Down).
fn classify_pose_region(kps: &[(f32, f32); 5]) -> usize {
    let eye_mid_x = 0.5 * (kps[0].0 + kps[1].0);
    let eye_mid_y = 0.5 * (kps[0].1 + kps[1].1);
    let mouth_mid_y = 0.5 * (kps[3].1 + kps[4].1);
    let eye_dist = ((kps[1].0 - kps[0].0).powi(2) + (kps[1].1 - kps[0].1).powi(2))
        .sqrt()
        .max(1.0);
    let em_dist = (mouth_mid_y - eye_mid_y).max(1.0);
    let yaw = (kps[2].0 - eye_mid_x) / eye_dist;
    let pitch = (kps[2].1 - eye_mid_y) / em_dist - 0.50;

    let yaw_norm = yaw / 0.11;
    let pitch_norm = pitch / 0.055;
    if yaw_norm.abs() < 1.0 && pitch_norm.abs() < 1.0 {
        return 0; // center
    }
    if yaw_norm.abs() >= pitch_norm.abs() {
        if yaw_norm < 0.0 { 1 } else { 2 } // left / right
    } else if pitch_norm < 0.0 {
        3 // up
    } else {
        4 // down
    }
}

struct PrototypeAccumulator {
    ir_sum: [f64; EMBEDDING_DIM],
    ir_wsum: f64,
    ir_count: usize,
    rgb_sum: [f64; EMBEDDING_DIM],
    rgb_wsum: f64,
    rgb_count: usize,
}

impl PrototypeAccumulator {
    fn new() -> Self {
        Self {
            ir_sum: [0.0; EMBEDDING_DIM],
            ir_wsum: 0.0,
            ir_count: 0,
            rgb_sum: [0.0; EMBEDDING_DIM],
            rgb_wsum: 0.0,
            rgb_count: 0,
        }
    }

    fn add_ir(&mut self, emb: &[f32; EMBEDDING_DIM], weight: f64) {
        for i in 0..EMBEDDING_DIM {
            self.ir_sum[i] += (emb[i] as f64) * weight;
        }
        self.ir_wsum += weight;
        self.ir_count += 1;
    }

    fn add_rgb(&mut self, emb: &[f32; EMBEDDING_DIM], weight: f64) {
        for i in 0..EMBEDDING_DIM {
            self.rgb_sum[i] += (emb[i] as f64) * weight;
        }
        self.rgb_wsum += weight;
        self.rgb_count += 1;
    }

    fn finalize_vec(sum: &[f64; EMBEDDING_DIM], count: usize) -> Option<[f32; EMBEDDING_DIM]> {
        if count == 0 {
            return None;
        }
        let mut norm_sq = 0.0f64;
        for &v in sum {
            norm_sq += v * v;
        }
        let norm = norm_sq.sqrt();
        if norm < 1e-6 {
            return None;
        }
        let mut out = [0.0f32; EMBEDDING_DIM];
        for i in 0..EMBEDDING_DIM {
            out[i] = (sum[i] / norm) as f32;
        }
        Some(out)
    }

    fn progress_pct(&self, has_ir: bool, has_rgb: bool) -> f64 {
        let n = match (has_ir, has_rgb) {
            (true, true) => self.ir_count.min(self.rgb_count),
            (true, false) => self.ir_count,
            (false, true) => self.rgb_count,
            (false, false) => 0,
        }
        .min(TARGET_FRAMES_PER_REGION);
        if n == 0 {
            0.0
        } else {
            // Coverage bonus (8%) on first hit + smooth variance-convergence (3% per extra frame) = 20% max/region
            (8.0 + ((n - 1) as f64) * 3.0).min(20.0)
        }
    }

    fn is_saturated(&self, has_ir: bool, has_rgb: bool) -> bool {
        self.progress_pct(has_ir, has_rgb) >= 20.0
    }

    fn zeroize(&mut self) {
        for slot in &mut self.ir_sum {
            unsafe { std::ptr::write_volatile(slot, 0.0) };
        }
        for slot in &mut self.rgb_sum {
            unsafe { std::ptr::write_volatile(slot, 0.0) };
        }
        self.ir_wsum = 0.0;
        self.rgb_wsum = 0.0;
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
}

impl Drop for PrototypeAccumulator {
    fn drop(&mut self) {
        self.zeroize();
    }
}

fn cli_enroll(cfg: &Config, username: &str, sensor: &str, count: usize) -> Result<(), String> {
    validate_username(username)?;
    let vault = open_vault(cfg);
    let mut engines = WarmEngines::load(cfg)?;
    let mut bank = match vault.load(username, false) {
        Ok(b) => b,
        Err(_) => ProfileBank::new_empty()?,
    };

    let mut collected_ir: Vec<(u64, BioHash)> = Vec::new();
    let mut collected_rgb: Vec<(u64, BioHash)> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last_cap = Instant::now() - Duration::from_secs(2);

    if sensor == "both" {
        let rgb_opt = open_rgb_source_for_uid(cfg, lookup_user_uid(username)).ok().flatten();
        let mut ir_opt = open_ir_source(cfg).ok().flatten();
        if ir_opt.is_none() && rgb_opt.is_none() {
            return Err("no usable IR or RGB sensor available".to_string());
        }
        if let Some(ref mut ir) = ir_opt {
            let _ = ir.read_frame(300);
        }
        let has_ir = ir_opt.is_some();
        let has_rgb = rgb_opt.is_some();
        let eng_name = if engines.npu.is_some() { "npu_r50" } else { "cpu_mbf" };

        // 5 quality-weighted pose-manifold sub-center accumulators (volatile-zeroized on Drop)
        let mut clusters: Vec<PrototypeAccumulator> = (0..5).map(|_| PrototypeAccumulator::new()).collect();
        let mut last_ir_vis: Option<(Vec<u8>, usize, usize, Option<FaceDetection>, Option<Vec<(f32, f32)>>)> = None;
        let mut last_rgb_vis: Option<(Vec<u8>, usize, usize, Option<FaceDetection>, Option<Vec<(f32, f32)>>)> = None;
        let mut last_pct: usize = 999;

        let report_pct = |cls: &[PrototypeAccumulator], prev: &mut usize| -> usize {
            let total_pct = cls
                .iter()
                .map(|c| c.progress_pct(has_ir, has_rgb))
                .sum::<f64>()
                .round()
                .clamp(0.0, 100.0) as usize;
            if total_pct != *prev {
                let rem: Vec<&str> = cls
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !c.is_saturated(has_ir, has_rgb))
                    .map(|(i, _)| REGION_NAMES[i])
                    .collect();
                println!("PERCENT {total_pct} {}", rem.join(","));
                *prev = total_pct;
            }
            total_pct
        };
        report_pct(&clusters, &mut last_pct);

        while Instant::now() < deadline {
            let mut cur_ir: Option<(f32, [f32; EMBEDDING_DIM], [(f32, f32); 5])> = None;
            if let Some(ref mut ir) = ir_opt {
                ir.trigger_emitter_if_ready();
                if let Some(frame) = ir.read_frame(250) {
                    let lit = !ir.has_active_emitter() || frame.metric >= ir.min_illuminated_span();
                    if lit {
                        let mut ir_det_opt = None;
                        let mut ir_lmk_opt = None;
                        if let Some((det, _, emb)) = engines.detect_and_encode_best(
                            &frame.rgb,
                            frame.width,
                            frame.height,
                            0.55,
                        )? {
                            if let Some(ref mut npu) = engines.npu {
                                ir_lmk_opt = npu
                                    .landmarks_106(
                                        &frame.rgb,
                                        frame.width,
                                        frame.height,
                                        [det.x1, det.y1, det.x2, det.y2],
                                    )
                                    .ok();
                            }
                            cur_ir = Some((det.score, emb, det.kps));
                            ir_det_opt = Some(det);
                        }
                        last_ir_vis = Some((frame.rgb, frame.width, frame.height, ir_det_opt, ir_lmk_opt));
                    }
                }
            }

            let mut cur_rgb: Option<(f32, [f32; EMBEDDING_DIM], [(f32, f32); 5])> = None;
            if let Some(ref rgb) = rgb_opt {
                if let Some(frame) = rgb.latest_frame() {
                    let det_thresh = if frame.metric < 30.0 { 0.45 } else { 0.55 };
                    let mut rgb_det_opt = None;
                    let mut rgb_lmk_opt = None;
                    if let Some((det, _, emb)) = engines.detect_and_encode_best(
                        &frame.rgb,
                        frame.width,
                        frame.height,
                        det_thresh,
                    )? {
                        if let Some(ref mut npu) = engines.npu {
                            rgb_lmk_opt = npu
                                .landmarks_106(
                                    &frame.rgb,
                                    frame.width,
                                    frame.height,
                                    [det.x1, det.y1, det.x2, det.y2],
                                )
                                .ok();
                        }
                        cur_rgb = Some((det.score, emb, det.kps));
                        rgb_det_opt = Some(det);
                    }
                    last_rgb_vis = Some((frame.rgb, frame.width, frame.height, rgb_det_opt, rgb_lmk_opt));
                }
            }

            if last_rgb_vis.is_some() || last_ir_vis.is_some() {
                meta_history::write_preview_frame(
                    last_rgb_vis.as_ref().map(|(b, w, h, d, l)| (b.as_slice(), *w, *h, d.as_ref(), l.as_deref())),
                    last_ir_vis.as_ref().map(|(b, w, h, d, l)| (b.as_slice(), *w, *h, d.as_ref(), l.as_deref())),
                );
            }

            let ready = match (has_ir, has_rgb) {
                (true, true) => cur_ir.is_some() && cur_rgb.is_some(),
                (true, false) => cur_ir.is_some(),
                (false, true) => cur_rgb.is_some(),
                (false, false) => false,
            };
            if !ready || last_cap.elapsed() < Duration::from_millis(180) {
                if let Some((_, ref mut e, _)) = cur_ir {
                    zeroize_f32(e);
                }
                if let Some((_, ref mut e, _)) = cur_rgb {
                    zeroize_f32(e);
                }
                if ir_opt.is_none() {
                    thread::sleep(Duration::from_millis(30));
                }
                continue;
            }

            let kps = cur_rgb
                .as_ref()
                .map(|(_, _, k)| k)
                .or_else(|| cur_ir.as_ref().map(|(_, _, k)| k))
                .unwrap();
            let reg = classify_pose_region(kps);

            // Quality-weighted accumulation into this pose sub-center (caps at TARGET_FRAMES_PER_REGION)
            if !clusters[reg].is_saturated(has_ir, has_rgb) {
                if let Some((sc, mut emb, _)) = cur_ir.take() {
                    let w = (sc as f64).clamp(0.5, 1.0).powi(2);
                    clusters[reg].add_ir(&emb, w);
                    zeroize_f32(&mut emb);
                }
                if let Some((sc, mut emb, _)) = cur_rgb.take() {
                    let w = (sc as f64).clamp(0.5, 1.0).powi(2);
                    clusters[reg].add_rgb(&emb, w);
                    zeroize_f32(&mut emb);
                }
                last_cap = Instant::now();
                let pct = report_pct(&clusters, &mut last_pct);
                println!(
                    "SAMPLE region={} frames={} pct={pct}% engine={eng_name}",
                    REGION_NAMES[reg],
                    clusters[reg].ir_count.max(clusters[reg].rgb_count)
                );
                if pct >= 100 {
                    break;
                }
            } else {
                if let Some((_, ref mut e, _)) = cur_ir {
                    zeroize_f32(e);
                }
                if let Some((_, ref mut e, _)) = cur_rgb {
                    zeroize_f32(e);
                }
            }
        }

        // Consolidate denoised 512D sub-center prototypes -> irreversible 512-bit BioHashes
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let total_frames: usize = clusters.iter().map(|c| c.ir_count.max(c.rgb_count)).sum();
        for c in &mut clusters {
            if let Some(mut proto_ir) = PrototypeAccumulator::finalize_vec(&c.ir_sum, c.ir_count) {
                collected_ir.push((ts, compute_biohash(&proto_ir, &bank.salt)));
                zeroize_f32(&mut proto_ir);
            }
            if let Some(mut proto_rgb) = PrototypeAccumulator::finalize_vec(&c.rgb_sum, c.rgb_count) {
                collected_rgb.push((ts, compute_biohash(&proto_rgb, &bank.salt)));
                zeroize_f32(&mut proto_rgb);
            }
            c.zeroize();
        }

        if collected_ir.is_empty() && collected_rgb.is_empty() {
            meta_history::clear_preview_frame();
            return Err("no IR or RGB face captured".to_string());
        }
        println!(
            "CONSOLIDATED frames={total_frames} -> prototypes(ir={}, rgb={}) engine={eng_name}",
            collected_ir.len(),
            collected_rgb.len()
        );
        if !collected_ir.is_empty() {
            bank.ir_anchor.extend(collected_ir);
            if bank.ir_anchor.len() > 10 {
                let drain = bank.ir_anchor.len() - 10;
                bank.ir_anchor.drain(0..drain);
            }
        }
        if !collected_rgb.is_empty() {
            bank.rgb_anchor.extend(collected_rgb);
            if bank.rgb_anchor.len() > 10 {
                let drain = bank.rgb_anchor.len() - 10;
                bank.rgb_anchor.drain(0..drain);
            }
        }
    } else if sensor == "ir" {
        let mut ir = open_ir_source(cfg)?.ok_or("IR backend is disabled in config")?;
        let _ = ir.read_frame(300);
        while collected_ir.len() < count && Instant::now() < deadline {
            ir.trigger_emitter_if_ready();
            let Some(frame) = ir.read_frame(300) else { continue };
            if ir.has_active_emitter() && frame.metric < ir.min_illuminated_span() {
                continue;
            }
            if last_cap.elapsed() < Duration::from_millis(400) {
                continue;
            }
            if let Some((det, _, mut emb)) =
                engines.detect_and_encode_best(&frame.rgb, frame.width, frame.height, 0.55)?
            {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let hash = compute_biohash(&emb, &bank.salt);
                zeroize_f32(&mut emb);
                collected_ir.push((ts, hash));
                last_cap = Instant::now();
                println!(
                    "PROGRESS ir {}/{} score={:.3} engine={}",
                    collected_ir.len(),
                    count,
                    det.score,
                    if engines.npu.is_some() { "npu_r50" } else { "cpu_mbf" }
                );
            }
        }
        if collected_ir.is_empty() {
            return Err("no IR face captured".to_string());
        }
        bank.ir_anchor.extend(collected_ir);
        if bank.ir_anchor.len() > 12 {
            let drain = bank.ir_anchor.len() - 12;
            bank.ir_anchor.drain(0..drain);
        }
    } else if sensor == "rgb" {
        let rgb = open_rgb_source(cfg)?.ok_or("RGB backend is disabled in config")?;
        while collected_rgb.len() < count && Instant::now() < deadline {
            let Some(frame) = rgb.latest_frame() else {
                thread::sleep(Duration::from_millis(30));
                continue;
            };
            if last_cap.elapsed() < Duration::from_millis(400) {
                thread::sleep(Duration::from_millis(30));
                continue;
            }
            if let Some((det, _, mut emb)) =
                engines.detect_and_encode_best(&frame.rgb, frame.width, frame.height, 0.55)?
            {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let hash = compute_biohash(&emb, &bank.salt);
                zeroize_f32(&mut emb);
                collected_rgb.push((ts, hash));
                last_cap = Instant::now();
                println!(
                    "PROGRESS rgb {}/{} score={:.3} engine={}",
                    collected_rgb.len(),
                    count,
                    det.score,
                    if engines.npu.is_some() { "npu_r50" } else { "cpu_mbf" }
                );
            }
        }
        if collected_rgb.is_empty() {
            return Err("no RGB face captured".to_string());
        }
        bank.rgb_anchor.extend(collected_rgb);
        if bank.rgb_anchor.len() > 12 {
            let drain = bank.rgb_anchor.len() - 12;
            bank.rgb_anchor.drain(0..drain);
        }
    } else {
        return Err("sensor must be 'both', 'ir', or 'rgb'".to_string());
    }

    meta_history::clear_preview_frame();
    vault.save(username, &bank)?;
    meta_history::write_user_meta(&cfg.vault_dir, username, &bank);
    println!(
        "DONE {sensor} user={username} vault={} ir_anchor={} rgb_anchor={}",
        vault.backend_name(),
        bank.ir_anchor.len(),
        bank.rgb_anchor.len()
    );
    Ok(())
}

fn cli_templates(cfg: &Config, args: &[String]) -> Result<(), String> {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("");
    let user = args.get(3).ok_or("usage: faceid-authd templates <sync-meta|delete> <user> ...")?;
    validate_username(user)?;
    let vault = open_vault(cfg);
    match sub {
        "sync-meta" => {
            let bank = vault.load(user, false)?;
            meta_history::write_user_meta(&cfg.vault_dir, user, &bank);
            println!(
                "SYNCED meta for '{user}': ir_anchor={} rgb_anchor={} ir_adaptive={} rgb_adaptive={}",
                bank.ir_anchor.len(),
                bank.rgb_anchor.len(),
                bank.ir_adaptive.len(),
                bank.rgb_adaptive.len()
            );
            Ok(())
        }
        "delete-group" => {
            let target_ts: u64 = args
                .get(4)
                .and_then(|s| s.parse().ok())
                .ok_or("usage: faceid-authd templates delete-group <user> <unix_ts>")?;
            let mut bank = vault.load(user, false)?;
            let before = bank.ir_anchor.len() + bank.rgb_anchor.len();
            bank.ir_anchor.retain(|(ts, _)| ts.abs_diff(target_ts) > 10);
            bank.rgb_anchor.retain(|(ts, _)| ts.abs_diff(target_ts) > 10);
            let after = bank.ir_anchor.len() + bank.rgb_anchor.len();
            if before == after {
                return Err(format!("no face group found near timestamp {target_ts}"));
            }
            if bank.ir_anchor.is_empty() && bank.rgb_anchor.is_empty() {
                vault.revoke(user)?;
                meta_history::remove_user_meta(&cfg.vault_dir, user);
                println!("DELETED last face -> revoked vault for '{user}'");
            } else {
                vault.save(user, &bank)?;
                meta_history::write_user_meta(&cfg.vault_dir, user, &bank);
                println!("DELETED face group ts={target_ts} for '{user}'");
            }
            Ok(())
        }
        "clear-adaptive" => {
            let mut bank = vault.load(user, false)?;
            bank.ir_adaptive.clear();
            bank.rgb_adaptive.clear();
            vault.save(user, &bank)?;
            meta_history::write_user_meta(&cfg.vault_dir, user, &bank);
            println!("CLEARED adaptive samples for '{user}'");
            Ok(())
        }
        "delete" => {
            let kind = args.get(4).map(|s| s.as_str()).unwrap_or("anchor");
            let idx: usize = args
                .get(5)
                .and_then(|s| s.parse().ok())
                .ok_or("usage: faceid-authd templates delete <user> <anchor|adaptive> <index>")?;
            let mut bank = vault.load(user, false)?;
            match kind {
                "anchor" => {
                    let mut removed = false;
                    if idx < bank.ir_anchor.len() {
                        bank.ir_anchor.remove(idx);
                        removed = true;
                    }
                    if idx < bank.rgb_anchor.len() {
                        bank.rgb_anchor.remove(idx);
                        removed = true;
                    }
                    if !removed {
                        return Err(format!("anchor index {idx} out of range"));
                    }
                }
                "adaptive" => {
                    let mut removed = false;
                    if idx < bank.ir_adaptive.len() {
                        bank.ir_adaptive.remove(idx);
                        removed = true;
                    }
                    if idx < bank.rgb_adaptive.len() {
                        bank.rgb_adaptive.remove(idx);
                        removed = true;
                    }
                    if !removed {
                        return Err(format!("adaptive index {idx} out of range"));
                    }
                }
                _ => return Err("kind must be 'anchor' or 'adaptive'".to_string()),
            }
            if bank.ir_anchor.is_empty() && bank.rgb_anchor.is_empty() {
                vault.revoke(user)?;
                meta_history::remove_user_meta(&cfg.vault_dir, user);
                println!("DELETED last template -> revoked vault for '{user}'");
            } else {
                vault.save(user, &bank)?;
                meta_history::write_user_meta(&cfg.vault_dir, user, &bank);
                println!(
                    "DELETED {kind}[{idx}] for '{user}' (remaining ir_anchor={} rgb_anchor={})",
                    bank.ir_anchor.len(),
                    bank.rgb_anchor.len()
                );
            }
            Ok(())
        }
        _ => Err("usage: faceid-authd templates <sync-meta <user> | delete <user> <anchor|adaptive> <index>>".to_string()),
    }
}

fn cli_test(cfg: &Config, username: &str) -> Result<(), String> {
    validate_username(username)?;
    let vault = open_vault(cfg);
    let mut bank = vault.load(username, false)?;
    let mut engines = WarmEngines::load(cfg)?;
    let stop = AtomicBool::new(false);
    let t0 = Instant::now();
    let out = verify_user(cfg, &mut engines, vault.as_ref(), username, &mut bank, true, &stop)?;
    meta_history::append_history(
        &cfg.vault_dir,
        username,
        out.passed,
        out.mode,
        out.ir_sim,
        out.rgb_sim,
        out.ear,
        out.liveness,
        out.skew_ms,
        out.learned,
    );
    println!(
        "RESULT {} mode={} elapsed={:.2}s IR_bh={:.3} RGB_bh={:.3} EAR={:.2} live={:.2} skew={:.0}ms learned={}",
        if out.passed { "OK" } else { "FAIL" },
        out.mode,
        t0.elapsed().as_secs_f64(),
        out.ir_sim,
        out.rgb_sim,
        out.ear,
        out.liveness,
        out.skew_ms,
        out.learned
    );
    if out.passed { Ok(()) } else { Err("verification failed".to_string()) }
}

fn cli_probe(cfg: &Config) -> Result<(), String> {
    let mut engines = WarmEngines::load(cfg)?;
    println!("Engine: {}", if engines.npu.is_some() { "Intel NPU 5-Layer (ResNet50 + 2d106det + MiniFASNetV2)" } else { "CPU MobileFaceNet (SCRFD + ArcFace)" });

    let rgb_src = open_rgb_source(cfg).ok().flatten();
    let mut ir_src = open_ir_source(cfg).ok().flatten();
    if let Some(ref mut ir) = ir_src {
        let _ = ir.read_frame(300);
        for _ in 0..8 {
            ir.trigger_emitter_if_ready();
            let Some(frame) = ir.read_frame(300) else { continue };
            if ir.has_active_emitter() && frame.metric < ir.min_illuminated_span() {
                continue;
            }
            if let Some((det, _, _)) =
                engines.pipe.detect_and_align_nchw(&frame.rgb, frame.width, frame.height, 0.55)?
            {
                println!("IR face: score={:.3}", det.score);
                if let Some(ref mut npu) = engines.npu {
                    let att = npu.check_attention(
                        &frame.rgb,
                        frame.width,
                        frame.height,
                        [det.x1, det.y1, det.x2, det.y2],
                        &det.kps,
                    )?;
                    println!(
                        "IR Attention: EAR={:.3} yaw={:.3} passed={}",
                        att.ear, att.yaw, att.passed
                    );
                }
                break;
            }
        }
    }
    if let Some(ref rgb) = rgb_src {
        for _ in 0..20 {
            let Some(frame) = rgb.latest_frame() else {
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            if let Some((det, _, _)) =
                engines.pipe.detect_and_align_nchw(&frame.rgb, frame.width, frame.height, 0.55)?
            {
                println!("RGB face: score={:.3} luma={:.1}", det.score, frame.metric);
                if let Some(ref mut npu) = engines.npu {
                    let liv = npu.check_liveness_rgb(
                        &frame.rgb,
                        frame.width,
                        frame.height,
                        [det.x1, det.y1, det.x2, det.y2],
                    )?;
                    println!(
                        "RGB Liveness (MiniFASNetV2): prob_real={:.4} passed={}",
                        liv.prob_real, liv.passed
                    );
                }
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

fn cli_status(cfg: &Config, username: Option<&str>) {
    let vault = open_vault(cfg);
    let dir = cfg.models_dir.trim_end_matches('/');
    let npu_models = Path::new(&format!("{dir}/w600k_r50.onnx")).exists()
        && Path::new(&format!("{dir}/2d106det.onnx")).exists()
        && Path::new(&format!("{dir}/minifasnet_v2.onnx")).exists();
    println!("Vault backend: {}", vault.backend_name());
    println!("TPM 2.0 ready: {}", has_tpm2());
    println!("Intel NPU dev: {}", Path::new("/dev/accel/accel0").exists());
    println!(
        "NPU 5-layer:   {}",
        cfg.npu_enabled && has_compiled_npu_support() && npu_models
    );
    println!("Models dir:    {}", cfg.models_dir);
    if let Some(u) = username {
        match vault.load(u, false) {
            Ok(b) => println!(
                "User '{u}': ir_anchor={}, rgb_anchor={}, ir_adaptive={}, rgb_adaptive={}",
                b.ir_anchor.len(),
                b.rgb_anchor.len(),
                b.ir_adaptive.len(),
                b.rgb_adaptive.len()
            ),
            Err(e) => println!("User '{u}': not enrolled ({e})"),
        }
    }
}

struct ModelSpec {
    role: &'static str,
    filename: &'static str,
    size_hint: &'static str,
    url: &'static str,
}

const MODEL_CATALOG: &[ModelSpec] = &[
    ModelSpec {
        role: "detector",
        filename: "det_500m.onnx",
        size_hint: "2.5 MB",
        url: "https://huggingface.co/immich-app/buffalo_s/resolve/main/detection/model.onnx",
    },
    ModelSpec {
        role: "detector",
        filename: "det_2.5g.onnx",
        size_hint: "3.3 MB",
        url: "https://huggingface.co/immich-app/buffalo_m/resolve/main/detection/model.onnx",
    },
    ModelSpec {
        role: "detector",
        filename: "det_10g.onnx",
        size_hint: "16.9 MB",
        url: "https://huggingface.co/immich-app/buffalo_l/resolve/main/detection/model.onnx",
    },
    ModelSpec {
        role: "recognizer",
        filename: "w600k_r50.onnx",
        size_hint: "167 MB",
        url: "https://huggingface.co/immich-app/buffalo_l/resolve/main/recognition/model.onnx",
    },
    ModelSpec {
        role: "recognizer",
        filename: "w600k_mbf.onnx",
        size_hint: "13 MB",
        url: "https://huggingface.co/immich-app/buffalo_s/resolve/main/recognition/model.onnx",
    },
    ModelSpec {
        role: "recognizer",
        filename: "glintr100.onnx",
        size_hint: "249 MB",
        url: "https://huggingface.co/immich-app/antelopev2/resolve/main/recognition/model.onnx",
    },
    ModelSpec {
        role: "attention",
        filename: "2d106det.onnx",
        size_hint: "4.8 MB",
        url: "https://huggingface.co/public-data/insightface/resolve/main/models/buffalo_l/2d106det.onnx",
    },
    ModelSpec {
        role: "liveness",
        filename: "minifasnet_v2.onnx",
        size_hint: "1.7 MB",
        url: "https://github.com/yakhyo/face-anti-spoofing/releases/download/weights/MiniFASNetV2.onnx",
    },
];

fn find_model_spec(filename: &str) -> Option<&'static ModelSpec> {
    MODEL_CATALOG.iter().find(|m| m.filename == filename)
}

fn download_model(models_dir: &str, filename: &str) -> Result<(), String> {
    if filename == "disabled" {
        return Ok(());
    }
    let spec = find_model_spec(filename)
        .ok_or_else(|| format!("unknown model candidate '{filename}'"))?;
    let dir = models_dir.trim_end_matches('/');
    std::fs::create_dir_all(dir).map_err(|e| format!("failed to create {dir}: {e}"))?;
    let dest = format!("{dir}/{filename}");
    if Path::new(&dest).exists() {
        let len = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        if len > 100_000 {
            println!("SKIP {filename} (already installed, {:.1} MB)", len as f64 / 1_048_576.0);
            return Ok(());
        }
    }
    let tmp = format!("{dest}.part");
    println!("DOWNLOAD {filename} ({}) <- {}", spec.size_hint, spec.url);
    let st = Command::new("/usr/bin/curl")
        .args(["-fL", "--retry", "2", "--connect-timeout", "15", "-o", &tmp, spec.url])
        .status()
        .map_err(|e| format!("failed to invoke curl: {e}"))?;
    if !st.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("curl failed downloading {filename}"));
    }
    let len = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if len < 100_000 {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("downloaded {filename} is unexpectedly small ({len} bytes)"));
    }
    let _ = Command::new("/usr/bin/chmod").args(["0644", &tmp]).status();
    std::fs::rename(&tmp, &dest).map_err(|e| format!("rename failed: {e}"))?;
    println!("INSTALLED {filename} ({:.1} MB)", len as f64 / 1_048_576.0);
    Ok(())
}

fn update_models_in_config(
    cfg_path: &str,
    detector: &str,
    recognizer: &str,
    attention: &str,
    liveness: &str,
) -> Result<(), String> {
    if let Some(parent) = Path::new(cfg_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let existing = std::fs::read_to_string(cfg_path).unwrap_or_default();
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_models_section = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_models_section = trimmed.eq_ignore_ascii_case("[models]");
            if in_models_section {
                continue;
            }
        }
        if in_models_section {
            continue;
        }
        out_lines.push(line.to_string());
    }
    while out_lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        out_lines.pop();
    }
    if !out_lines.is_empty() {
        out_lines.push(String::new());
    }
    out_lines.push("[models]".to_string());
    out_lines.push(format!("detector = \"{detector}\""));
    out_lines.push(format!("recognizer = \"{recognizer}\""));
    out_lines.push(format!("attention = \"{attention}\""));
    out_lines.push(format!("liveness = \"{liveness}\""));
    out_lines.push(String::new());

    std::fs::write(cfg_path, out_lines.join("\n"))
        .map_err(|e| format!("failed to write {cfg_path}: {e}"))?;
    println!("SAVED [models] to {cfg_path}");
    Ok(())
}

fn cli_models(cfg: &Config, cfg_path: &str, args: &[String]) -> Result<(), String> {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("list");
    let dir = cfg.models_dir.trim_end_matches('/');
    match sub {
        "list" => {
            println!("Models directory: {dir}");
            println!(
                "Selected: detector={} recognizer={} attention={} liveness={}",
                cfg.detector_model, cfg.recognizer_model, cfg.attention_model, cfg.liveness_model
            );
            for m in MODEL_CATALOG {
                let p = format!("{dir}/{}", m.filename);
                let status = if let Ok(meta) = std::fs::metadata(&p) {
                    format!("INSTALLED ({:.1} MB)", meta.len() as f64 / 1_048_576.0)
                } else {
                    format!("missing ({})", m.size_hint)
                };
                println!("  [{:<10}] {:<20} {}", m.role, m.filename, status);
            }
            Ok(())
        }
        "download" => {
            let name = args.get(3).ok_or("usage: faceid-authd models download <filename>")?;
            download_model(&cfg.models_dir, name)
        }
        "download-selected" => {
            for m in [
                cfg.detector_model.as_str(),
                cfg.recognizer_model.as_str(),
                cfg.attention_model.as_str(),
                cfg.liveness_model.as_str(),
            ] {
                download_model(&cfg.models_dir, m)?;
            }
            Ok(())
        }
        "apply" => {
            let det = args.get(3).ok_or("usage: faceid-authd models apply <det> <rec> <att> <liv>")?;
            let rec = args.get(4).ok_or("missing recognizer")?;
            let att = args.get(5).ok_or("missing attention")?;
            let liv = args.get(6).ok_or("missing liveness")?;
            for (role, val) in [("detector", det.as_str()), ("recognizer", rec.as_str())] {
                let spec = find_model_spec(val)
                    .ok_or_else(|| format!("unknown {role} model '{val}'"))?;
                if spec.role != role {
                    return Err(format!("'{val}' is not a {role} model"));
                }
            }
            for (role, val) in [("attention", att.as_str()), ("liveness", liv.as_str())] {
                if val != "disabled" {
                    let spec = find_model_spec(val)
                        .ok_or_else(|| format!("unknown {role} model '{val}'"))?;
                    if spec.role != role {
                        return Err(format!("'{val}' is not a {role} model"));
                    }
                }
            }

            download_model(&cfg.models_dir, det)?;
            download_model(&cfg.models_dir, rec)?;
            download_model(&cfg.models_dir, att)?;
            download_model(&cfg.models_dir, liv)?;
            update_models_in_config(cfg_path, det, rec, att, liv)?;

            let _ = Command::new("/usr/bin/systemctl")
                .args(["try-restart", "faceid-auth.service"])
                .status();
            println!("APPLIED detector={det} recognizer={rec} attention={att} liveness={liv}");
            Ok(())
        }
        _ => Err("usage: faceid-authd models <list|download <file>|download-selected|apply <det> <rec> <att> <liv>>".to_string()),
    }
}

fn send_socket_cmd(socket_path: &str, cmd: &str) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("failed to connect to {socket_path}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    stream
        .write_all(cmd.as_bytes())
        .map_err(|e| format!("write failed: {e}"))?;
    let _ = stream.flush();
    let mut resp = [0u8; 32];
    let n = stream.read(&mut resp).unwrap_or(0);
    let reply = std::str::from_utf8(&resp[..n]).unwrap_or("").trim();
    if reply == "OK" {
        Ok(())
    } else {
        Err(format!("daemon replied '{reply}'"))
    }
}

/// Desktop-agnostic lockscreen watcher: listens to systemd-logind (`Lock`/`Unlock`/`LockedHint`/
/// `PrepareForSleep`) and freedesktop `ScreenSaver` (`ActiveChanged`), preloading NPU models
/// the instant the lockscreen appears and unloading them on unlock.
fn cli_watch_lock(cfg: &Config) -> Result<(), String> {
    let sock_sys = cfg.socket_path.clone();
    let t_sys = thread::spawn(move || {
        let mut child = match Command::new("/usr/bin/dbus-monitor")
            .args([
                "--system",
                "type='signal',interface='org.freedesktop.login1.Session'",
                "type='signal',interface='org.freedesktop.DBus.Properties',arg0='org.freedesktop.login1.Session'",
                "type='signal',interface='org.freedesktop.login1.Manager',member='PrepareForSleep'",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("watch-lock: failed to spawn system dbus-monitor: {e}");
                return;
            }
        };
        let Some(stdout) = child.stdout.take() else { return };
        let mut pending: Option<&'static str> = None;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let l = line.trim();
            if l.contains("member=Lock") && l.contains("org.freedesktop.login1.Session") {
                eprintln!("watch-lock: login1 Lock -> PRELOAD");
                let _ = send_socket_cmd(&sock_sys, "PRELOAD\n");
                pending = None;
            } else if l.contains("member=Unlock") && l.contains("org.freedesktop.login1.Session") {
                eprintln!("watch-lock: login1 Unlock -> UNLOAD");
                let _ = send_socket_cmd(&sock_sys, "UNLOAD\n");
                pending = None;
            } else if l.contains("member=PrepareForSleep") {
                pending = Some("sleep");
            } else if l.contains("\"LockedHint\"") {
                pending = Some("locked_hint");
            } else if let Some(kind) = pending {
                if l.contains("boolean true") {
                    if kind == "locked_hint" {
                        eprintln!("watch-lock: LockedHint=true -> PRELOAD");
                        let _ = send_socket_cmd(&sock_sys, "PRELOAD\n");
                    }
                    pending = None;
                } else if l.contains("boolean false") {
                    if kind == "sleep" {
                        eprintln!("watch-lock: resume from sleep -> PRELOAD");
                        let _ = send_socket_cmd(&sock_sys, "PRELOAD\n");
                    } else if kind == "locked_hint" {
                        eprintln!("watch-lock: LockedHint=false -> UNLOAD");
                        let _ = send_socket_cmd(&sock_sys, "UNLOAD\n");
                    }
                    pending = None;
                }
            }
        }
        let _ = child.wait();
    });

    let sock_sess = cfg.socket_path.clone();
    let t_sess = thread::spawn(move || {
        let mut child = match Command::new("/usr/bin/dbus-monitor")
            .args([
                "--session",
                "type='signal',interface='org.freedesktop.ScreenSaver',member='ActiveChanged'",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return,
        };
        let Some(stdout) = child.stdout.take() else { return };
        let mut expect_bool = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let l = line.trim();
            if l.contains("member=ActiveChanged") {
                expect_bool = true;
            } else if expect_bool {
                if l.contains("boolean true") {
                    eprintln!("watch-lock: ScreenSaver active -> PRELOAD");
                    let _ = send_socket_cmd(&sock_sess, "PRELOAD\n");
                    expect_bool = false;
                } else if l.contains("boolean false") {
                    eprintln!("watch-lock: ScreenSaver inactive -> UNLOAD");
                    let _ = send_socket_cmd(&sock_sess, "UNLOAD\n");
                    expect_bool = false;
                }
            }
        }
        let _ = child.wait();
    });

    eprintln!("faceid-authd: watch-lock active (listening to login1 + ScreenSaver)");
    let _ = t_sys.join();
    let _ = t_sess.join();
    Ok(())
}

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  faceid-authd serve                    (persistent systemd socket daemon, Accept=no)");
    eprintln!("  faceid-authd                          (one-shot systemd socket daemon, Accept=yes)");
    eprintln!("  faceid-authd preload                  (pre-warm NPU/ONNX models in daemon now)");
    eprintln!("  faceid-authd unload                   (free NPU/ONNX models in daemon now)");
    eprintln!("  faceid-authd watch-lock               (auto-preload on lockscreen, unload on unlock)");
    eprintln!("  faceid-authd detect                   (probe IR/RGB/NPU/TPM2 hardware)");
    eprintln!("  faceid-authd probe                    (live NPU Attention + MiniFASNetV2 probe)");
    eprintln!("  faceid-authd models <list|download|download-selected|apply>");
    eprintln!("  faceid-authd enroll <user> [both|ir|rgb] [count]");
    eprintln!("  faceid-authd test <user>");
    eprintln!("  faceid-authd revoke <user>            (delete & revoke user BioHash template)");
    eprintln!("  faceid-authd status [user]");
}

fn main() {
    let cfg_path = std::env::var("FACEID_CONFIG").unwrap_or_else(|_| DEFAULT_CONFIG_PATH.to_string());
    let cfg = Config::load_or_default(&cfg_path);
    let args: Vec<String> = std::env::args().collect();

    if args.len() < 2 {
        run_oneshot_socket_daemon(cfg);
        return;
    }

    let res = match args[1].as_str() {
        "serve" | "--serve-loop" => run_persistent_daemon(cfg),
        "preload" => send_socket_cmd(&cfg.socket_path, "PRELOAD\n").map(|()| println!("PRELOADED")),
        "unload" => send_socket_cmd(&cfg.socket_path, "UNLOAD\n").map(|()| println!("UNLOADED")),
        "watch-lock" => cli_watch_lock(&cfg),
        "detect" => {
            cli_detect();
            Ok(())
        }
        "probe" => cli_probe(&cfg),
        "models" => cli_models(&cfg, &cfg_path, &args),
        "enroll" => {
            let Some(user) = args.get(2) else {
                print_usage();
                std::process::exit(2);
            };
            let sensor = args.get(3).map(|s| s.as_str()).unwrap_or("both");
            let count = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(9);
            cli_enroll(&cfg, user, sensor, count)
        }
        "test" => {
            let Some(user) = args.get(2) else {
                print_usage();
                std::process::exit(2);
            };
            cli_test(&cfg, user)
        }
        "revoke" => {
            let Some(user) = args.get(2) else {
                print_usage();
                std::process::exit(2);
            };
            open_vault(&cfg).revoke(user).map(|()| {
                meta_history::remove_user_meta(&cfg.vault_dir, user);
                println!("REVOKED BioHash template for user '{user}'");
            })
        }
        "templates" => cli_templates(&cfg, &args),
        "history" => {
            if args.get(2).map(|s| s.as_str()) == Some("clear") {
                meta_history::clear_history(&cfg.vault_dir).map(|()| println!("HISTORY CLEARED"))
            } else {
                Err("usage: faceid-authd history clear".to_string())
            }
        }
        "status" => {
            cli_status(&cfg, args.get(2).map(|s| s.as_str()));
            Ok(())
        }
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        _ => {
            print_usage();
            std::process::exit(2);
        }
    };

    if let Err(e) = res {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

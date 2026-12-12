//! Pure-Rust, zero-Python, multi-user Linux biometric authentication daemon & CLI (`faceid-authd`).
//!
//! Run without arguments under `systemd` socket activation (`faceid-auth@.service`),
//! or invoke CLI subcommands: `detect`, `enroll`, `test`, `revoke`, `status`.

use std::ffi::{c_int, c_uint, c_void};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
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
use faceid_onnx::FacePipeline;
use faceid_sensors::{detect::detect_hardware, open_ir_source, open_rgb_source};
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

fn load_pipeline(cfg: &Config) -> Result<FacePipeline, String> {
    let det = format!("{}/det_500m.onnx", cfg.models_dir.trim_end_matches('/'));
    let rec = format!("{}/w600k_mbf.onnx", cfg.models_dir.trim_end_matches('/'));
    FacePipeline::load(&det, &rec)
}

struct VerifyOutcome {
    passed: bool,
    ir_sim: f32,
    rgb_sim: f32,
    skew_ms: f64,
    mode: &'static str,
    learned: bool,
}

fn verify_user(
    cfg: &Config,
    vault: &dyn TemplateVault,
    username: &str,
    bank: &mut ProfileBank,
    allow_adaptive_save: bool,
    stop: &AtomicBool,
) -> Result<VerifyOutcome, String> {
    let mut pipe = load_pipeline(cfg)?;

    let ir_anchor_hashes: Vec<BioHash> = bank.ir_anchor.iter().map(|(_, h)| *h).collect();
    let rgb_anchor_hashes: Vec<BioHash> = bank.rgb_anchor.iter().map(|(_, h)| *h).collect();
    let ir_adapt_hashes: Vec<BioHash> = bank.ir_adaptive.iter().map(|(_, h)| *h).collect();
    let rgb_adapt_hashes: Vec<BioHash> = bank.rgb_adaptive.iter().map(|(_, h)| *h).collect();

    // Open RGB first (required by Intel IPU6 pipelines), then open IR simultaneously.
    let rgb_src = if !rgb_anchor_hashes.is_empty() {
        open_rgb_source(cfg).ok().flatten()
    } else {
        None
    };
    if stop.load(Ordering::Acquire) {
        return Ok(VerifyOutcome {
            passed: false, ir_sim: -1.0, rgb_sim: -1.0, skew_ms: 0.0, mode: "cancelled", learned: false,
        });
    }
    let mut ir_src = if !ir_anchor_hashes.is_empty() {
        open_ir_source(cfg)?
    } else {
        None
    };
    if ir_src.is_none() && rgb_src.is_none() {
        return Err("no usable IR or RGB sensor available".to_string());
    }

    if let Some(ref mut ir) = ir_src {
        let _ = ir.read_frame(250);
    }

    let deadline = Instant::now() + Duration::from_secs(cfg.face_timeout_secs);
    let mut paired_hits = 0u32;
    let mut dark_ir_hits = 0u32;
    let mut single_hits = 0u32;
    let mut best_ir = -1.0f32;
    let mut best_rgb = -1.0f32;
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
            let Some(mut ir_res) =
                pipe.detect_and_encode(&ir_frame.rgb, ir_frame.width, ir_frame.height, 0.55)?
            else {
                paired_hits = 0;
                dark_ir_hits = 0;
                continue;
            };
            let mut ir_hash = compute_biohash(&ir_res.embedding, &bank.salt);
            zeroize_f32(&mut ir_res.embedding);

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
                if let Some(mut rgb_res) = pipe.detect_and_encode(
                    &rgb_frame.rgb,
                    rgb_frame.width,
                    rgb_frame.height,
                    rgb_det_thresh,
                )? {
                    let mut rgb_hash = compute_biohash(&rgb_res.embedding, &bank.salt);
                    zeroize_f32(&mut rgb_res.embedding);

                    let rgb_anchor_sim = max_biohash_similarity(&rgb_anchor_hashes, &rgb_hash);
                    let rgb_adapt_sim = if rgb_adapt_hashes.is_empty() {
                        -1.0
                    } else {
                        max_biohash_similarity(&rgb_adapt_hashes, &rgb_hash)
                    };
                    let rgb_sim = rgb_anchor_sim.max(rgb_adapt_sim);
                    best_rgb = best_rgb.max(rgb_sim);

                    let dx = (ir_res.center_norm.0 - rgb_res.center_norm.0).abs();
                    let dy = (ir_res.center_norm.1 - rgb_res.center_norm.1).abs();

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
                                vault.save(username, bank).is_ok()
                            } else {
                                false
                            };
                            zeroize_u64(&mut ir_hash);
                            zeroize_u64(&mut rgb_hash);
                            return Ok(VerifyOutcome {
                                passed: true,
                                ir_sim: best_ir,
                                rgb_sim: best_rgb,
                                skew_ms: last_skew,
                                mode: "simultaneous_ir_rgb_biohash",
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
                            skew_ms: last_skew,
                            mode: "dark_active_ir_biohash",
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
                        skew_ms: 0.0,
                        mode: "ir_only_biohash",
                        learned: false,
                    });
                }
            }
        } else if let Some(ref rgb) = rgb_src {
            let Some(rgb_frame) = rgb.latest_frame() else {
                thread::sleep(Duration::from_millis(25));
                continue;
            };
            if let Some(mut rgb_res) =
                pipe.detect_and_encode(&rgb_frame.rgb, rgb_frame.width, rgb_frame.height, 0.55)?
            {
                let mut rgb_hash = compute_biohash(&rgb_res.embedding, &bank.salt);
                zeroize_f32(&mut rgb_res.embedding);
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
                            skew_ms: 0.0,
                            mode: "rgb_only_biohash",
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

fn run_socket_daemon(cfg: Config) {
    let dup_fd = unsafe { dup(0) };
    if dup_fd < 0 {
        std::process::exit(1);
    }
    let mut stream = unsafe { UnixStream::from_raw_fd(dup_fd) };
    let ok = handle_socket_client(
        &cfg,
        stream.try_clone().unwrap_or_else(|_| std::process::exit(1)),
    );
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = stream.write_all(if ok { b"OK\n" } else { b"FAIL\n" });
    let _ = stream.flush();
}

fn handle_socket_client(cfg: &Config, mut stream: UnixStream) -> bool {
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
    let (face_only, username) = match line.split_once(' ') {
        Some(("FACEv2", u)) => (true, u.to_string()),
        Some(("AUTHv2", u)) => (false, u.to_string()),
        _ => return false,
    };
    if validate_username(&username).is_err() {
        return false;
    }

    // Security check: only root or the target user's own session may request auth for `username`.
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
    let t_face = {
        let s = Arc::clone(&stop);
        let w = Arc::clone(&winner);
        thread::spawn(move || {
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
            match verify_user(&cfg_face, vault.as_ref(), &user_face, &mut bank, true, &s) {
                Ok(out) if out.passed => {
                    let mut guard = w.lock().unwrap();
                    if guard.is_none() {
                        *guard = Some(format!(
                            "{}(IR_bh={:.3},RGB_bh={:.3},skew={:.0}ms,learned={})",
                            out.mode, out.ir_sim, out.rgb_sim, out.skew_ms, out.learned
                        ));
                    }
                    s.store(true, Ordering::Release);
                }
                Ok(out) => {
                    eprintln!(
                        "faceid-authd: face not matched for {user_face} (best IR_bh={:.3}, RGB_bh={:.3})",
                        out.ir_sim, out.rgb_sim
                    );
                }
                Err(e) => eprintln!("faceid-authd: face error: {e}"),
            }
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
        eprintln!("faceid-authd: UNLOCKED {username} via {}", method.unwrap());
    } else {
        eprintln!("faceid-authd: ENDED without match for {username}");
    }
    ok
}

fn cli_detect() {
    let r = detect_hardware();
    println!("=== faceid-rs Hardware Detection ===");
    println!("TPM 2.0 (systemd-creds): {}", if r.has_tpm2 { "YES" } else { "NO (will fallback to host key)" });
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

fn cli_enroll(cfg: &Config, username: &str, sensor: &str, count: usize) -> Result<(), String> {
    validate_username(username)?;
    let vault = open_vault(cfg);
    let mut pipe = load_pipeline(cfg)?;
    let mut bank = match vault.load(username, false) {
        Ok(b) => b,
        Err(_) => ProfileBank::new_empty()?,
    };

    let mut collected: Vec<(u64, BioHash)> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut last_cap = Instant::now() - Duration::from_secs(2);

    if sensor == "ir" {
        let mut ir = open_ir_source(cfg)?.ok_or("IR backend is disabled in config")?;
        let _ = ir.read_frame(300);
        while collected.len() < count && Instant::now() < deadline {
            ir.trigger_emitter_if_ready();
            let Some(frame) = ir.read_frame(300) else { continue };
            if ir.has_active_emitter() && frame.metric < ir.min_illuminated_span() {
                continue;
            }
            if last_cap.elapsed() < Duration::from_millis(400) {
                continue;
            }
            if let Some(mut res) = pipe.detect_and_encode(&frame.rgb, frame.width, frame.height, 0.55)? {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let hash = compute_biohash(&res.embedding, &bank.salt);
                zeroize_f32(&mut res.embedding);
                collected.push((ts, hash));
                last_cap = Instant::now();
                println!("PROGRESS ir {}/{} score={:.3}", collected.len(), count, res.det.score);
            }
        }
        if collected.is_empty() {
            return Err("no IR face captured".to_string());
        }
        bank.ir_anchor.extend(collected);
        if bank.ir_anchor.len() > 12 {
            let drain = bank.ir_anchor.len() - 12;
            bank.ir_anchor.drain(0..drain);
        }
    } else if sensor == "rgb" {
        let rgb = open_rgb_source(cfg)?.ok_or("RGB backend is disabled in config")?;
        while collected.len() < count && Instant::now() < deadline {
            let Some(frame) = rgb.latest_frame() else {
                thread::sleep(Duration::from_millis(30));
                continue;
            };
            if last_cap.elapsed() < Duration::from_millis(400) {
                thread::sleep(Duration::from_millis(30));
                continue;
            }
            if let Some(mut res) = pipe.detect_and_encode(&frame.rgb, frame.width, frame.height, 0.55)? {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let hash = compute_biohash(&res.embedding, &bank.salt);
                zeroize_f32(&mut res.embedding);
                collected.push((ts, hash));
                last_cap = Instant::now();
                println!("PROGRESS rgb {}/{} score={:.3}", collected.len(), count, res.det.score);
            }
        }
        if collected.is_empty() {
            return Err("no RGB face captured".to_string());
        }
        bank.rgb_anchor.extend(collected);
        if bank.rgb_anchor.len() > 12 {
            let drain = bank.rgb_anchor.len() - 12;
            bank.rgb_anchor.drain(0..drain);
        }
    } else {
        return Err("sensor must be 'ir' or 'rgb'".to_string());
    }

    vault.save(username, &bank)?;
    println!(
        "DONE {sensor} user={username} vault={} ir_anchor={} rgb_anchor={}",
        vault.backend_name(),
        bank.ir_anchor.len(),
        bank.rgb_anchor.len()
    );
    Ok(())
}

fn cli_test(cfg: &Config, username: &str) -> Result<(), String> {
    validate_username(username)?;
    let vault = open_vault(cfg);
    let mut bank = vault.load(username, false)?;
    let stop = AtomicBool::new(false);
    let t0 = Instant::now();
    let out = verify_user(cfg, vault.as_ref(), username, &mut bank, true, &stop)?;
    println!(
        "RESULT {} mode={} elapsed={:.2}s IR_bh={:.3} RGB_bh={:.3} skew={:.0}ms learned={}",
        if out.passed { "OK" } else { "FAIL" },
        out.mode,
        t0.elapsed().as_secs_f64(),
        out.ir_sim,
        out.rgb_sim,
        out.skew_ms,
        out.learned
    );
    if out.passed { Ok(()) } else { Err("verification failed".to_string()) }
}

fn cli_status(cfg: &Config, username: Option<&str>) {
    let vault = open_vault(cfg);
    println!("Vault backend: {}", vault.backend_name());
    println!("TPM 2.0 ready: {}", has_tpm2());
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

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  faceid-authd                          (systemd socket daemon mode)");
    eprintln!("  faceid-authd detect                   (probe IR/RGB/TPM2 hardware)");
    eprintln!("  faceid-authd enroll <user> <ir|rgb> [count]");
    eprintln!("  faceid-authd test <user>");
    eprintln!("  faceid-authd revoke <user>            (delete & revoke user BioHash template)");
    eprintln!("  faceid-authd status [user]");
}

fn main() {
    let cfg_path = std::env::var("FACEID_CONFIG").unwrap_or_else(|_| DEFAULT_CONFIG_PATH.to_string());
    let cfg = Config::load_or_default(&cfg_path);
    let args: Vec<String> = std::env::args().collect();

    if args.len() < 2 {
        run_socket_daemon(cfg);
        return;
    }

    let res = match args[1].as_str() {
        "detect" => {
            cli_detect();
            Ok(())
        }
        "enroll" => {
            let Some(user) = args.get(2) else {
                print_usage();
                std::process::exit(2);
            };
            let sensor = args.get(3).map(|s| s.as_str()).unwrap_or("ir");
            let count = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(5);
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
                println!("REVOKED BioHash template for user '{user}'");
            })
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

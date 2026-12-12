//! Zero-dependency pure-Rust PAM authentication module (`libpam_faceid.so`).
//!
//! Decoupled from any specific desktop environment or lockscreen. Configure behavior
//! via standard PAM module arguments:
//!
//!   auth sufficient pam_faceid.so mode=face_only timeout=8
//!   auth sufficient pam_faceid.so mode=parallel_fprint timeout=35
//!   auth sufficient pam_faceid.so socket=/run/faceid-rs/auth.sock
//!
//! Strictly fail-closed: returns `PAM_AUTH_ERR` on any error, timeout, or invalid user.

#![allow(non_camel_case_types)]

use std::ffi::{CStr, c_char, c_int};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const PAM_SUCCESS: c_int = 0;
const PAM_AUTH_ERR: c_int = 7;

const DEFAULT_SOCK_PATH: &str = "/run/faceid-rs/auth.sock";

#[repr(C)]
pub struct pam_handle_t {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pam_get_user(
        pamh: *mut pam_handle_t,
        user: *mut *const c_char,
        prompt: *const c_char,
    ) -> c_int;
}

struct PamArgs {
    parallel_fprint: bool,
    timeout_secs: Option<u64>,
    socket_path: String,
}

impl PamArgs {
    fn parse(argc: c_int, argv: *const *const c_char) -> Self {
        let mut args = Self {
            parallel_fprint: false,
            timeout_secs: None,
            socket_path: DEFAULT_SOCK_PATH.to_string(),
        };
        if argc <= 0 || argv.is_null() {
            return args;
        }
        for i in 0..(argc as isize) {
            let ptr = unsafe { *argv.offset(i) };
            if ptr.is_null() {
                continue;
            }
            let Ok(tok) = unsafe { CStr::from_ptr(ptr) }.to_str() else {
                continue;
            };
            if let Some(val) = tok.strip_prefix("mode=") {
                args.parallel_fprint = val == "parallel_fprint";
            } else if let Some(val) = tok.strip_prefix("timeout=") {
                if let Ok(secs) = val.parse::<u64>() {
                    args.timeout_secs = Some(secs.clamp(2, 120));
                }
            } else if let Some(val) = tok.strip_prefix("socket=") {
                if val.starts_with('/') && val.len() <= 200 {
                    args.socket_path = val.to_string();
                }
            }
        }
        args
    }
}

fn get_valid_username(pamh: *mut pam_handle_t) -> Option<String> {
    let mut ptr: *const c_char = std::ptr::null();
    let rc = unsafe { pam_get_user(pamh, &mut ptr, std::ptr::null()) };
    if rc != PAM_SUCCESS || ptr.is_null() {
        return None;
    }
    let user = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
    if user.is_empty() || user.len() > 64 || user == "." || user == ".." {
        return None;
    }
    if !user
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return None;
    }
    Some(user.to_string())
}

fn authenticate_via_socket(args: &PamArgs, username: &str) -> bool {
    let mut stream = match UnixStream::connect(&args.socket_path) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let read_secs = args
        .timeout_secs
        .unwrap_or(if args.parallel_fprint { 35 } else { 8 });
    if stream
        .set_read_timeout(Some(Duration::from_secs(read_secs)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .is_err()
    {
        return false;
    }
    let verb = if args.parallel_fprint { "AUTHv2" } else { "FACEv2" };
    let msg = format!("{verb} {username}\n");
    if stream.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    match stream.read(&mut buf) {
        Ok(n) if n >= 2 => &buf[..2] == b"OK",
        _ => false,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_authenticate(
    pamh: *mut pam_handle_t,
    _flags: c_int,
    argc: c_int,
    argv: *const *const c_char,
) -> c_int {
    let ok = std::panic::catch_unwind(|| {
        if pamh.is_null() {
            return false;
        }
        let Some(username) = get_valid_username(pamh) else {
            return false;
        };
        let args = PamArgs::parse(argc, argv);
        authenticate_via_socket(&args, &username)
    })
    .unwrap_or(false);

    if ok { PAM_SUCCESS } else { PAM_AUTH_ERR }
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_setcred(
    _pamh: *mut pam_handle_t,
    _flags: c_int,
    _argc: c_int,
    _argv: *const *const c_char,
) -> c_int {
    PAM_SUCCESS
}

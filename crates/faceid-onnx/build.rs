use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=c/ort_shim.c");
    println!("cargo:rerun-if-env-changed=ORT_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=ORT_LIB_DIR");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj_path = out_dir.join("ort_shim.o");
    let lib_path = out_dir.join("libort_shim.a");

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let mut cmd = Command::new(&cc);
    cmd.args(["-O2", "-fPIC", "-c", "c/ort_shim.c", "-o"])
        .arg(&obj_path);

    if let Ok(inc) = env::var("ORT_INCLUDE_DIR") {
        cmd.arg(format!("-I{inc}"));
    } else {
        for candidate in [
            "/usr/include",
            "/usr/include/onnxruntime",
            "/usr/local/include",
            "/usr/local/include/onnxruntime",
        ] {
            if std::path::Path::new(candidate).exists() {
                cmd.arg(format!("-I{candidate}"));
            }
        }
    }

    let status = cmd.status().expect("failed to invoke C compiler for ort_shim.c");
    assert!(
        status.success(),
        "failed to compile c/ort_shim.c (is onnxruntime-dev / onnxruntime installed?)"
    );

    let ar = env::var("AR").unwrap_or_else(|_| "ar".to_string());
    let ar_status = Command::new(&ar)
        .args(["rcs"])
        .arg(&lib_path)
        .arg(&obj_path)
        .status()
        .expect("failed to invoke ar");
    assert!(ar_status.success(), "ar failed to create libort_shim.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    if let Ok(lib_dir) = env::var("ORT_LIB_DIR") {
        println!("cargo:rustc-link-search=native={lib_dir}");
    }
    println!("cargo:rustc-link-lib=static=ort_shim");
    println!("cargo:rustc-link-lib=dylib=onnxruntime");
}

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=c/ort_shim.c");
    println!("cargo:rerun-if-changed=c/ov_auth_shim.c");
    println!("cargo:rerun-if-env-changed=ORT_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=ORT_LIB_DIR");
    println!("cargo:rustc-check-cfg=cfg(has_openvino_npu)");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let ar = env::var("AR").unwrap_or_else(|_| "ar".to_string());

    // 1. Compile minimal ONNX Runtime C shim
    let obj_path = out_dir.join("ort_shim.o");
    let lib_path = out_dir.join("libort_shim.a");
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
            if Path::new(candidate).exists() {
                cmd.arg(format!("-I{candidate}"));
            }
        }
    }
    let status = cmd.status().expect("failed to invoke C compiler for ort_shim.c");
    assert!(
        status.success(),
        "failed to compile c/ort_shim.c (is onnxruntime installed?)"
    );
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

    // 2. Auto-detect OpenVINO C API for Intel NPU (ResNet50 + 2d106det Attention + MiniFASNetV2)
    if Path::new("/usr/include/openvino/c/openvino.h").exists() {
        let ov_obj = out_dir.join("ov_auth_shim.o");
        let ov_lib = out_dir.join("libov_auth_shim.a");
        let st = Command::new(&cc)
            .args(["-O2", "-fPIC", "-c", "c/ov_auth_shim.c", "-o"])
            .arg(&ov_obj)
            .status()
            .expect("failed to compile c/ov_auth_shim.c");
        if st.success() {
            let ar_st = Command::new(&ar)
                .args(["rcs"])
                .arg(&ov_lib)
                .arg(&ov_obj)
                .status()
                .expect("failed to archive libov_auth_shim.a");
            if ar_st.success() {
                println!("cargo:rustc-cfg=has_openvino_npu");
                println!("cargo:rustc-link-lib=static=ov_auth_shim");
                println!("cargo:rustc-link-lib=dylib=openvino_c");
            }
        }
    }
}

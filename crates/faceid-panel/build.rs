use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_gtk4_adw)");
    println!("cargo:rerun-if-changed=build.rs");

    let ok = Command::new("pkg-config")
        .args(["--exists", "gtk4", "libadwaita-1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if ok {
        println!("cargo:rustc-cfg=has_gtk4_adw");
        println!("cargo:rustc-link-lib=dylib=adwaita-1");
        println!("cargo:rustc-link-lib=dylib=gtk-4");
        println!("cargo:rustc-link-lib=dylib=gio-2.0");
        println!("cargo:rustc-link-lib=dylib=gobject-2.0");
        println!("cargo:rustc-link-lib=dylib=glib-2.0");
    }
}

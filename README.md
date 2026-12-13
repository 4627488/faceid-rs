# faceid-rs

**Zero-Python, zero-third-party-crate, pure-Rust biometric authentication engine & cross-desktop control panel for Linux.**

A modern, memory-safe, privacy-preserving successor to Python/dlib face unlock tools — designed for **Wayland & X11 lockscreens** (`hyprlock`, `DankMaterialShell`, `swaylock`, `KDE Plasma`, `GDM`, `SDDM`, `sudo`).

## Key Features

- **100% Pure Rust, Zero Crates.io Dependencies**: The PAM module (`libpam_faceid.so`), persistent authentication daemon (`faceid-authd`), and GTK4/Libadwaita control panel (`faceid-panel`) all compile offline with zero external Rust crates, eliminating Python runtime and supply-chain attack surface.
- **5-Layer Security Pipeline (Optional Intel NPU via OpenVINO)**:
  1. **Active IR + Simultaneous RGB Anti-TOCTOU**: Captures IR and RGB frames within `<= 250 ms` skew and enforces spatial alignment + 2 consecutive hits.
  2. **Heavyweight ResNet50 ArcFace Backbone (`w600k_r50.onnx`)**: Auto-offloaded to Intel NPU (`/dev/accel/accel0`, ~10 ms/frame warm) when OpenVINO and NPU models are installed, with automatic fallback to CPU MobileFaceNet (`w600k_mbf.onnx`).
  3. **Attention-Aware Gaze & Open-Eye Gate (`2d106det.onnx`)**: Apple Face ID–style Eye Aspect Ratio (`EAR >= 0.22`) and head yaw (`<= 0.36`) check (~1.4 ms on NPU) — blocks unlocking while sleeping, eyes closed, or looking away.
  4. **RGB Texture Anti-Spoofing (`minifasnet_v2.onnx`)**: Silent-Face-Anti-Spoofing liveness network (~1.1 ms on NPU) detecting high-resolution prints, screens, and mask seams.
  5. **ISO/IEC 24745 Biometric Template Protection**: 512-bit irreversible/cancelable BioHash (256-bit `/dev/urandom` salt) sealed in **Hardware TPM 2.0** (`systemd-creds --with-key=tpm2`) with volatile memory zeroization. Raw float embeddings are **never written to disk**.
- **On-Lock Preload & Auto-Unload (`faceid-authd watch-lock`)**: Keeps 0 MB of NPU/ONNX weights in RAM during normal desktop use; the instant the lockscreen appears (via `systemd-logind` `Lock` / `LockedHint` / `PrepareForSleep` or `ScreenSaver`), models preload in ~0.58s and automatically unload after unlock or idle timeout.
- **Cross-Desktop Pure-Rust Control Panel & Setup Wizard (`faceid-panel`)**: Native GTK4 + Libadwaita GUI with i18n (`en`, `zh_CN`, `zh_TW`) and built-in model switcher/downloader (zero Python, zero Qt/KDE lock-in) — works seamlessly on **Hyprland, Sway, GNOME, KDE Plasma, XFCE, and DankMaterialShell**.
- **Windows Hello-Like Dark-Room Fallback & Anti-Drift Adaptive Learning**: Allows high-confidence active-IR unlock in dark rooms (`RGB mean < 18.0`), and learns new lighting/glasses only during verified simultaneous IR+RGB unlocks anchored to immutable enrollment templates.
- **Pluggable Hardware Backends**: Standard **UVC V4L2** IR & RGB cameras (including native **Microsoft UVC 1.5 `MSXU_CONTROL_FACE_AUTHENTICATION`** alternating-frame IR illumination — zero external tools or out-of-tree kernel modules needed), plus **Intel IPU6 / MIPI** (`libcamera` RGB + Himax HM1092 10-bit RAW IR) and companion eye-safe IR illuminator driver [dio5644-ir-dkms](https://github.com/4627488/dio5644-ir-dkms).

## Architecture

```text
crates/
├── faceid-core/     # ISO/IEC 24745 BioHash, volatile zeroize, TOML config, anti-drift learning
├── faceid-vault/    # Multi-user TemplateVault (TPM 2.0 systemd-creds / host-key / plain)
├── faceid-onnx/     # Minimal C-ABI shim over libonnxruntime + optional OpenVINO Intel NPU engine
├── faceid-sensors/  # Pluggable IrSource / RgbSource (UVC V4L2, libcamera, Intel IPU6 HM1092)
├── faceid-authd/    # Persistent NPU socket daemon + CLI (serve / detect / probe / enroll / test / revoke / status)
├── faceid-panel/    # Pure-Rust GTK4 + Libadwaita cross-desktop GUI control panel (direct C FFI)
└── pam-faceid/      # Pure-Rust fail-closed PAM cdylib
```

## Prerequisites

- **Rust toolchain** (`cargo` / `rustc` edition 2024)
- **ONNX Runtime** C library & headers (`onnxruntime`)
- **GStreamer** (`gst-launch-1.0`, `gst-plugins-good`, optionally `gst-plugin-libcamera` for MIPI/IPU6 cameras)
- **systemd** (for `systemd-creds` TPM 2.0 sealing and socket activation)
- **Optional — Intel NPU 5-Layer Acceleration**: `openvino` + `openvino-intel-npu-plugin` + `intel-npu-driver` (auto-detected at build time; builds cleanly without it)
- **Optional — Desktop Control Panel**: `gtk4` + `libadwaita-1` (`pkg-config` auto-detected at build time)
- **ONNX Models** (not bundled in Git due to upstream licenses; place in `/usr/local/share/faceid-models/`, root-owned `0644`):
  - Required baseline: `det_500m.onnx` (SCRFD), `w600k_mbf.onnx` (MobileFaceNet ArcFace)
  - Optional NPU 5-layer upgrades: `w600k_r50.onnx` (ResNet50 ArcFace), `2d106det.onnx` (106-pt Attention landmarks), `minifasnet_v2.onnx` (Silent-Face-Anti-Spoofing)

## Build & Install

```bash
cargo build --release --workspace

sudo install -Dm755 target/release/faceid-authd /usr/local/bin/faceid-authd
sudo install -Dm755 target/release/faceid-panel /usr/local/bin/faceid-panel
sudo install -Dm755 target/release/libpam_faceid.so /usr/local/lib/security/pam_faceid.so
sudo install -Dm644 packaging/config.toml.example /etc/faceid-rs/config.toml
sudo install -Dm644 packaging/faceid-auth.socket /etc/systemd/system/faceid-auth.socket
sudo install -Dm644 packaging/faceid-auth.service /etc/systemd/system/faceid-auth.service
install -Dm644 packaging/org.faceid_rs.Panel.desktop ~/.local/share/applications/org.faceid_rs.Panel.desktop

sudo systemctl daemon-reload
sudo systemctl enable --now faceid-auth.socket faceid-auth.service
```

## Quick Start

```bash
# 1. Probe IR/RGB cameras, Intel NPU, and TPM 2.0 status
sudo faceid-authd detect
sudo faceid-authd probe

# 2. Enroll IR + RGB anchors simultaneously in one pass (sealed into TPM 2.0 as BioHashes)
sudo faceid-authd enroll "$USER"

# 3. Test live 5-layer verification (or launch the GUI control panel: `faceid-panel`)
sudo faceid-authd test "$USER"

# 4. Check status or revoke/rotate templates anytime
sudo faceid-authd status "$USER"
sudo faceid-authd revoke "$USER"
```

See [packaging/pam-examples.conf](packaging/pam-examples.conf) to enable face unlock in `hyprlock`, `dankshell`, `kde-fingerprint`, `swaylock`, `gdm`, or `sudo`, and [SECURITY.md](SECURITY.md) for the full threat model.

## License

Dual-licensed under **MIT** or **Apache-2.0** at your option.
Note: Third-party ONNX model weights (`det_500m.onnx`, `w600k_mbf.onnx`, `w600k_r50.onnx`, `2d106det.onnx`, `minifasnet_v2.onnx`) are downloaded separately by the user and remain subject to their respective upstream licenses.

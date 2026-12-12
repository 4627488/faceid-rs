# faceid-rs

**Zero-Python, zero-third-party-crate, pure-Rust biometric authentication engine for Linux.**

A modern, memory-safe, privacy-preserving successor to Python/dlib face unlock tools — designed for **Wayland & X11 lockscreens** (`hyprlock`, `DankMaterialShell`, `swaylock`, `KDE Plasma`, `GDM`, `SDDM`, `sudo`).

## Key Features

- **100% Pure Rust, Zero Crates.io Dependencies**: Both the PAM module (`libpam_faceid.so`) and the socket-activated daemon (`faceid-authd`) compile offline with zero external Rust crates, eliminating Python runtime and supply-chain attack surface.
- **Simultaneous Anti-TOCTOU Dual-Sensor (Active IR + RGB)**: Captures IR and RGB frames within a tight time window (`<= 250 ms` skew) and verifies spatial alignment + 2 consecutive hits, defeating phone/screen replay and printed photo spoofing.
- **Windows Hello-Like Dark-Room Fallback**: When the room is genuinely dark (raw RGB mean `< 18.0`), seamlessly allows high-confidence active-IR unlock without weakening daytime strict IR+RGB enforcement.
- **ISO/IEC 24745 Biometric Template Protection**:
  - **512-bit Irreversible & Cancelable BioHash**: Projects 512D ArcFace vectors via streaming random Gaussian hyperplanes (256-bit `/dev/urandom` salt) into 64-byte binary SimHashes. Raw float embeddings are **never written to disk**.
  - **Hardware TPM 2.0 Static Encryption**: Seals each user's BioHash bank via `systemd-creds encrypt --with-key=tpm2` (automatically falls back to `--with-key=host` on machines without TPM 2.0).
  - **Volatile Memory Zeroization**: Immediately scrubs raw float vectors, decrypted buffers, and salts using `ptr::write_volatile` + `compiler_fence(SeqCst)`.
- **Anti-Drift Adaptive Learning (Anchor + Adaptive Dual-Bank)**: Learns new lighting/angles/glasses only during verified simultaneous IR+RGB unlocks while strictly anchoring to immutable enrollment templates.
- **Pluggable Hardware Backends**:
  - Standard **UVC V4L2** IR & RGB cameras (ThinkPad, Dell XPS, Surface, HP, etc.)
  - **Intel IPU6 / MIPI** (`libcamera` RGB + Himax HM1092 10-bit RAW IR)
  - Companion eye-safe IR illuminator driver: [dio5644-ir-dkms](https://github.com/4627488/dio5644-ir-dkms)
- **Multi-User & Desktop-Agnostic PAM**: Configure `mode=face_only` or `mode=parallel_fprint` directly in `/etc/pam.d/*`.

## Architecture

```text
crates/
├── faceid-core/     # ISO/IEC 24745 BioHash, volatile zeroize, TOML config, anti-drift learning
├── faceid-vault/    # Multi-user TemplateVault (TPM 2.0 systemd-creds / host-key / plain)
├── faceid-onnx/     # Minimal C-ABI shim over system libonnxruntime (SCRFD + ArcFace 512D)
├── faceid-sensors/  # Pluggable IrSource / RgbSource (UVC V4L2, libcamera, Intel IPU6 HM1092)
├── faceid-authd/    # Socket-activated daemon + CLI (detect / enroll / test / revoke / status)
└── pam-faceid/      # Pure-Rust fail-closed PAM cdylib
```

## Prerequisites

- **Rust toolchain** (`cargo` / `rustc` edition 2024)
- **ONNX Runtime** C library & headers (e.g., Arch: `onnxruntime`; Debian/Ubuntu/Fedora: `onnxruntime` dev package)
- **GStreamer** (`gst-launch-1.0`, `gst-plugins-good`, optionally `gst-plugin-libcamera` for MIPI/IPU6 cameras)
- **systemd** (for `systemd-creds` TPM 2.0 sealing and socket activation)
- **ONNX Models** (not bundled in Git due to InsightFace non-commercial research license):
  Place InsightFace `buffalo_sc` / `det_500m.onnx` (SCRFD) and `w600k_mbf.onnx` (ArcFace WebFace600K) into `/usr/local/share/faceid-models/` (root-owned `0644`).

## Build & Install

```bash
cargo build --release

sudo install -Dm755 target/release/faceid-authd /usr/local/bin/faceid-authd
sudo install -Dm755 target/release/libpam_faceid.so /usr/local/lib/security/pam_faceid.so
sudo install -Dm644 packaging/config.toml.example /etc/faceid-rs/config.toml
sudo install -Dm644 packaging/faceid-auth.socket /etc/systemd/system/faceid-auth.socket
sudo install -Dm644 packaging/faceid-auth@.service /etc/systemd/system/faceid-auth@.service

sudo systemctl daemon-reload
sudo systemctl enable --now faceid-auth.socket
```

## Quick Start

```bash
# 1. Probe your IR/RGB cameras and TPM 2.0 status
sudo faceid-authd detect

# 2. Enroll IR and RGB anchors for your user (sealed into TPM 2.0 as BioHashes)
sudo faceid-authd enroll "$USER" ir 5
sudo faceid-authd enroll "$USER" rgb 5

# 3. Test live verification
sudo faceid-authd test "$USER"

# 4. Check status or revoke/rotate templates anytime
sudo faceid-authd status "$USER"
sudo faceid-authd revoke "$USER"
```

See [packaging/pam-examples.conf](packaging/pam-examples.conf) to enable face unlock in `hyprlock`, `dankshell`, `kde-fingerprint`, `swaylock`, `gdm`, or `sudo`, and [SECURITY.md](SECURITY.md) for the full threat model.

## License

Dual-licensed under **MIT** or **Apache-2.0** at your option.
Note: Third-party ONNX model weights (`det_500m.onnx`, `w600k_mbf.onnx`) are downloaded separately by the user and remain subject to their upstream InsightFace licenses.

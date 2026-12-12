# Security Model & Architecture (`faceid-rs`)

This document provides an honest security assessment of `faceid-rs` with reference to **ISO/IEC 30107 (PAD)**, **ISO/IEC 24745 (Biometric Information Protection)**, and **NIST SP 800-63B**.

## 1. Presentation Attack Detection (PAD)

- **Simultaneous IR + RGB (`|t_ir - t_rgb| <= 250 ms`)**: Both sensors stream concurrently, closing the TOCTOU window where an attacker switches targets between sequential scans.
- **Spatial Consistency**: Normalized face center coordinates between IR and RGB must align (`|dx| < 0.28, |dy| < 0.28`).
- **Dark-Room Fallback**: Active IR high-confidence match (`>= 0.58`, 2 consecutive frames) is permitted **only** when the raw RGB frame is genuinely dark (`mean < 18.0`), and **never** triggers adaptive learning.
- **Known Limitation**: Standard 2D IR + 2D RGB laptops lack structured-light / ToF 3D depth sensors; while highly resistant to screens and printed photos, they do not offer hardware-grade immunity against laboratory 3D silicone masks or identical twins.

## 2. Biometric Template Protection (ISO/IEC 24745)

1. **Irreversibility & Unlinkability (Cancelable BioHashing)**:
   - Raw 512D ArcFace float embeddings are projected on the fly into 512-bit (64-byte) binary BioHashes using a per-user 256-bit `/dev/urandom` salt and streaming Box-Muller Gaussian hyperplanes.
   - Raw float vectors are **never stored on disk**. Running `faceid-authd revoke <user>` discards the salt and permanently invalidates all previous templates.
2. **Hardware TPM 2.0 Sealing**:
   - Templates are encrypted at rest via `systemd-creds encrypt --with-key=tpm2` under `/var/lib/faceid-rs/<user>.cred` (`root:root 0600`), protecting against offline disk theft.
3. **Volatile Memory Zeroization**:
   - Raw float embeddings, decrypted buffers, and salts are scrubbed with `ptr::write_volatile` + `compiler_fence(SeqCst)` immediately after use and on `Drop`.

## 3. System Isolation & Honest Trust Boundary

- **Fail-Closed PAM**: `libpam_faceid.so` catches panics across FFI and returns `PAM_AUTH_ERR` on any I/O, timeout, or username validation error.
- **Peer Credential Verification**: `faceid-authd` verifies `SO_PEERCRED` so only `root` or the target user's own UID can initiate authentication for that user.
- **Systemd Sandbox**: Runs on demand via socket activation with `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`, `ProtectKernelModules=yes`, and `RestrictAddressFamilies=AF_UNIX AF_NETLINK`.
- **Trust Boundary**: Like all host-OS Linux biometric daemons (and unlike hardware Secure Enclaves / Windows Hello ESS VTL1), `faceid-rs` protects against offline disk extraction, template inversion, and unprivileged local attackers, but cannot prevent a persistent live `root` / kernel-level compromise from intercepting camera frames at runtime. Biometrics should be used for local convenience unlock only, never as a replacement for LUKS full-disk encryption passphrases.

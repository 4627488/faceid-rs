//! Multi-user biometric template vault with TPM 2.0 sealing (`systemd-creds`),
//! host-key fallback, and volatile memory zeroization.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use faceid_core::biohash::zeroize_bytes;
use faceid_core::config::{Config, VaultBackend};
use faceid_core::profile::ProfileBank;

const O_NOFOLLOW: i32 = 0o400000;
const O_CLOEXEC: i32 = 0o2000000;

/// Strict POSIX username validator to prevent path traversal in multi-user vaults.
pub fn validate_username(user: &str) -> Result<(), String> {
    if user.is_empty() || user.len() > 64 || user == "." || user == ".." {
        return Err("invalid username".to_string());
    }
    if !user
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("username contains disallowed characters".to_string());
    }
    Ok(())
}

pub trait TemplateVault: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn template_path(&self, username: &str) -> Result<PathBuf, String>;
    fn load(&self, username: &str, require_root_owned: bool) -> Result<ProfileBank, String>;
    fn save(&self, username: &str, bank: &ProfileBank) -> Result<(), String>;
    fn revoke(&self, username: &str) -> Result<(), String>;
}

pub fn has_tpm2() -> bool {
    Command::new("/usr/bin/systemd-creds")
        .arg("has-tpm2")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn has_systemd_creds() -> bool {
    Path::new("/usr/bin/systemd-creds").exists()
}

pub fn open_vault(cfg: &Config) -> Box<dyn TemplateVault> {
    let dir = PathBuf::from(&cfg.vault_dir);
    match cfg.vault_backend {
        VaultBackend::Tpm2Creds => Box::new(SystemdCredsVault::new(dir, true)),
        VaultBackend::HostCreds => Box::new(SystemdCredsVault::new(dir, false)),
        VaultBackend::PlainBioHash => Box::new(PlainBioHashVault::new(dir)),
        VaultBackend::Auto => {
            if has_systemd_creds() && has_tpm2() {
                Box::new(SystemdCredsVault::new(dir, true))
            } else if has_systemd_creds() {
                Box::new(SystemdCredsVault::new(dir, false))
            } else {
                Box::new(PlainBioHashVault::new(dir))
            }
        }
    }
}

pub struct SystemdCredsVault {
    dir: PathBuf,
    use_tpm2: bool,
}

impl SystemdCredsVault {
    pub fn new(dir: PathBuf, use_tpm2: bool) -> Self {
        Self { dir, use_tpm2 }
    }

    fn cred_name(username: &str) -> String {
        format!("faceid_biohash_{username}")
    }
}

impl TemplateVault for SystemdCredsVault {
    fn backend_name(&self) -> &'static str {
        if self.use_tpm2 { "systemd-creds(tpm2)" } else { "systemd-creds(host)" }
    }

    fn template_path(&self, username: &str) -> Result<PathBuf, String> {
        validate_username(username)?;
        Ok(self.dir.join(format!("{username}.cred")))
    }

    fn load(&self, username: &str, require_root_owned: bool) -> Result<ProfileBank, String> {
        let path = self.template_path(username)?;
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        if !meta.file_type().is_file() || meta.len() > 2 * 1024 * 1024 {
            return Err("invalid credential file".to_string());
        }
        if require_root_owned && (meta.uid() != 0 || (meta.mode() & 0o022) != 0) {
            return Err(format!("untrusted permissions on {}", path.display()));
        }

        let name = Self::cred_name(username);
        let out = Command::new("/usr/bin/systemd-creds")
            .args([
                "decrypt",
                &format!("--name={name}"),
                path.to_str().ok_or("non-UTF8 path")?,
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("failed to run systemd-creds decrypt: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "systemd-creds decrypt failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }

        let mut plaintext = out.stdout;
        let parsed = std::str::from_utf8(&plaintext)
            .map_err(|_| "decrypted payload is not valid UTF-8".to_string())
            .and_then(|s| ProfileBank::from_v3_str(s, true));
        zeroize_bytes(&mut plaintext);
        parsed
    }

    fn save(&self, username: &str, bank: &ProfileBank) -> Result<(), String> {
        let path = self.template_path(username)?;
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("create vault dir failed: {e}"))?;
        let tmp_path = self.dir.join(format!("{username}.cred.tmp.{}", std::process::id()));
        let key_arg = if self.use_tpm2 { "--with-key=tpm2" } else { "--with-key=host" };
        let name = Self::cred_name(username);

        let mut payload = bank.to_v3_bytes();
        let mut child = Command::new("/usr/bin/systemd-creds")
            .args([
                "encrypt",
                key_arg,
                &format!("--name={name}"),
                "-",
                tmp_path.to_str().ok_or("non-UTF8 tmp path")?,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                zeroize_bytes(&mut payload);
                format!("failed to run systemd-creds encrypt: {e}")
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            let wr = stdin.write_all(&payload);
            zeroize_bytes(&mut payload);
            wr.map_err(|e| format!("write to systemd-creds stdin failed: {e}"))?;
        } else {
            zeroize_bytes(&mut payload);
        }

        let out = child
            .wait_with_output()
            .map_err(|e| format!("wait systemd-creds failed: {e}"))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!(
                "systemd-creds encrypt failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
        std::fs::rename(&tmp_path, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("atomic rename failed: {e}")
        })
    }

    fn revoke(&self, username: &str) -> Result<(), String> {
        let path = self.template_path(username)?;
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("revoke failed: {e}"))?;
        }
        Ok(())
    }
}

pub struct PlainBioHashVault {
    dir: PathBuf,
}

impl PlainBioHashVault {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
}

impl TemplateVault for PlainBioHashVault {
    fn backend_name(&self) -> &'static str {
        "plain_biohash_json"
    }

    fn template_path(&self, username: &str) -> Result<PathBuf, String> {
        validate_username(username)?;
        Ok(self.dir.join(format!("{username}.biohash.json")))
    }

    fn load(&self, username: &str, require_root_owned: bool) -> Result<ProfileBank, String> {
        let path = self.template_path(username)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_CLOEXEC)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let meta = file.metadata().map_err(|e| format!("stat failed: {e}"))?;
        if !meta.file_type().is_file() || meta.len() > 2 * 1024 * 1024 {
            return Err("invalid profile file".to_string());
        }
        if require_root_owned && (meta.uid() != 0 || (meta.mode() & 0o022) != 0) {
            return Err(format!("untrusted permissions on {}", path.display()));
        }
        let mut raw = Vec::new();
        file.read_to_end(&mut raw).map_err(|e| format!("read failed: {e}"))?;
        let parsed = std::str::from_utf8(&raw)
            .map_err(|_| "profile not valid UTF-8".to_string())
            .and_then(|s| ProfileBank::from_v3_str(s, true));
        zeroize_bytes(&mut raw);
        parsed
    }

    fn save(&self, username: &str, bank: &ProfileBank) -> Result<(), String> {
        let path = self.template_path(username)?;
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("create vault dir failed: {e}"))?;
        let tmp_path = self
            .dir
            .join(format!("{username}.biohash.json.tmp.{}", std::process::id()));
        let mut payload = bank.to_v3_bytes();
        let res = (|| -> Result<(), String> {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(O_NOFOLLOW | O_CLOEXEC)
                .open(&tmp_path)
                .map_err(|e| format!("open tmp failed: {e}"))?;
            f.write_all(&payload).map_err(|e| format!("write tmp failed: {e}"))?;
            let _ = f.sync_all();
            Ok(())
        })();
        zeroize_bytes(&mut payload);
        res?;
        std::fs::rename(&tmp_path, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("atomic rename failed: {e}")
        })
    }

    fn revoke(&self, username: &str) -> Result<(), String> {
        let path = self.template_path(username)?;
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("revoke failed: {e}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_usernames() {
        assert!(validate_username("alice").is_ok());
        assert!(validate_username("bob_01").is_ok());
        assert!(validate_username("../root").is_err());
        assert!(validate_username("a/b").is_err());
        assert!(validate_username("").is_err());
    }

    #[test]
    fn plain_vault_roundtrip() {
        let dir = std::env::temp_dir().join(format!("faceid_vault_test_{}", std::process::id()));
        let vault = PlainBioHashVault::new(dir.clone());
        let mut bank = ProfileBank::new_empty().unwrap();
        bank.ir_anchor.push((42, [7u64; 8]));
        vault.save("testuser", &bank).unwrap();
        let loaded = vault.load("testuser", false).unwrap();
        assert_eq!(loaded.ir_anchor, bank.ir_anchor);
        vault.revoke("testuser").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

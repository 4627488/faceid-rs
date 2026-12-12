//! ISO/IEC 24745 BioHash ProfileBank + Anti-Drift Anchor/Adaptive Dual-Bank Engine.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::biohash::{
    BioHash, biohash_from_hex, biohash_to_hex, generate_salt, hex_decode, hex_encode,
    zeroize_bytes, zeroize_u64,
};
use crate::config::Config;

/// Stores ONLY a 256-bit cancelable salt and 512-bit irreversible binary BioHashes.
/// Automatically zeroizes all sensitive memory on drop.
pub struct ProfileBank {
    pub salt: [u8; 32],
    pub ir_anchor: Vec<(u64, BioHash)>,
    pub rgb_anchor: Vec<(u64, BioHash)>,
    pub ir_adaptive: Vec<(u64, BioHash)>,
    pub rgb_adaptive: Vec<(u64, BioHash)>,
}

impl ProfileBank {
    pub fn new_empty() -> Result<Self, String> {
        Ok(Self {
            salt: generate_salt()?,
            ir_anchor: Vec::new(),
            rgb_anchor: Vec::new(),
            ir_adaptive: Vec::new(),
            rgb_adaptive: Vec::new(),
        })
    }

    /// Evaluate anti-drift Anchor + Adaptive dual-bank update rules.
    /// Returns `true` if `self` was mutated and should be re-sealed to storage.
    #[allow(clippy::too_many_arguments)]
    pub fn try_adaptive_update(
        &mut self,
        cfg: &Config,
        ir_hash: &BioHash,
        rgb_hash: &BioHash,
        ir_anchor_sim: f32,
        rgb_anchor_sim: f32,
        ir_all_sim: f32,
        rgb_all_sim: f32,
        now_secs: u64,
    ) -> bool {
        if !cfg.adaptive_enabled {
            return false;
        }
        let last_ts = self
            .ir_adaptive
            .iter()
            .chain(self.rgb_adaptive.iter())
            .map(|(t, _)| *t)
            .max()
            .unwrap_or(0);
        if now_secs.saturating_sub(last_ts) < cfg.adaptive_cooldown_secs {
            return false;
        }

        let mut updated = false;
        if ir_anchor_sim >= cfg.adaptive_ir_anchor_min && ir_all_sim < cfg.adaptive_novelty_max_sim
        {
            self.ir_adaptive.push((now_secs, *ir_hash));
            if self.ir_adaptive.len() > cfg.adaptive_max_per_sensor {
                let drain = self.ir_adaptive.len() - cfg.adaptive_max_per_sensor;
                self.ir_adaptive.drain(0..drain);
            }
            updated = true;
        }
        if rgb_anchor_sim >= cfg.adaptive_rgb_anchor_min
            && rgb_all_sim < cfg.adaptive_novelty_max_sim
        {
            self.rgb_adaptive.push((now_secs, *rgb_hash));
            if self.rgb_adaptive.len() > cfg.adaptive_max_per_sensor {
                let drain = self.rgb_adaptive.len() - cfg.adaptive_max_per_sensor;
                self.rgb_adaptive.drain(0..drain);
            }
            updated = true;
        }
        updated
    }

    pub fn to_v3_bytes(&self) -> Vec<u8> {
        let mut out = String::with_capacity(8192);
        let salt_hex = hex_encode(&self.salt);
        out.push_str(
            "{\n  \"version\": 3,\n  \"format\": \"iso24745_biohash_512\",\n  \"model\": \"scrfd_500m+arcface_w600k_mbf\",\n",
        );
        out.push_str(&format!("  \"salt\": \"{salt_hex}\",\n"));
        format_bucket(&mut out, "ir", &self.ir_anchor, true);
        format_bucket(&mut out, "rgb", &self.rgb_anchor, true);
        format_bucket(&mut out, "ir_adaptive", &self.ir_adaptive, true);
        format_bucket(&mut out, "rgb_adaptive", &self.rgb_adaptive, false);
        out.push_str("}\n");
        out.into_bytes()
    }

    pub fn from_v3_str(json: &str, require_any_anchor: bool) -> Result<Self, String> {
        let salt_hex = extract_json_string(json, "salt")?;
        let mut salt_vec = hex_decode(&salt_hex)?;
        if salt_vec.len() != 32 {
            zeroize_bytes(&mut salt_vec);
            return Err(format!("invalid salt length {} (expected 32)", salt_vec.len()));
        }
        let mut salt = [0u8; 32];
        salt.copy_from_slice(&salt_vec);
        zeroize_bytes(&mut salt_vec);

        let ir_anchor = parse_biohash_bucket(json, "ir")?;
        let rgb_anchor = parse_biohash_bucket(json, "rgb")?;
        let ir_adaptive = parse_biohash_bucket(json, "ir_adaptive")?;
        let rgb_adaptive = parse_biohash_bucket(json, "rgb_adaptive")?;
        if require_any_anchor && ir_anchor.is_empty() && rgb_anchor.is_empty() {
            return Err("profile contains no enrolled BioHash anchors".to_string());
        }
        Ok(Self {
            salt,
            ir_anchor,
            rgb_anchor,
            ir_adaptive,
            rgb_adaptive,
        })
    }
}

impl Drop for ProfileBank {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.salt);
        for (_, h) in &mut self.ir_anchor {
            zeroize_u64(h);
        }
        for (_, h) in &mut self.rgb_anchor {
            zeroize_u64(h);
        }
        for (_, h) in &mut self.ir_adaptive {
            zeroize_u64(h);
        }
        for (_, h) in &mut self.rgb_adaptive {
            zeroize_u64(h);
        }
    }
}

fn format_bucket(out: &mut String, name: &str, items: &[(u64, BioHash)], trailing_comma: bool) {
    out.push_str(&format!("  \"{name}\": [\n"));
    for (idx, (ts, h)) in items.iter().enumerate() {
        let hex = biohash_to_hex(h);
        out.push_str(&format!("    {{\"ts\": {ts}, \"hash\": \"{hex}\"}}"));
        if idx + 1 < items.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str(if trailing_comma { "  ],\n" } else { "  ]\n" });
}

fn extract_json_string(json: &str, key: &str) -> Result<String, String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle).ok_or_else(|| format!("missing key {key}"))?;
    let rest = &json[start + needle.len()..];
    let colon = rest.find(':').ok_or_else(|| format!("missing colon for {key}"))?;
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return Err(format!("expected string value for {key}"));
    }
    let val_rest = &after_colon[1..];
    let end = val_rest
        .find('"')
        .ok_or_else(|| format!("unterminated string for {key}"))?;
    Ok(val_rest[..end].to_string())
}

fn parse_biohash_bucket(json: &str, key: &str) -> Result<Vec<(u64, BioHash)>, String> {
    let needle = format!("\"{key}\"");
    let Some(start) = json.find(&needle) else {
        return Ok(Vec::new());
    };
    let rest = &json[start + needle.len()..];
    let arr_open = rest.find('[').ok_or_else(|| format!("missing array {key}"))?;
    let mut depth = 0i32;
    let mut end_idx = None;
    for (i, ch) in rest[arr_open..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end_idx = Some(arr_open + i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let slice = &rest[arr_open..end_idx.ok_or_else(|| format!("unclosed array {key}"))?];

    let mut result = Vec::new();
    let mut pos = 0usize;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    while let Some(hpos) = slice[pos..].find("\"hash\"") {
        let header_slice = &slice[pos..pos + hpos];
        let ts = header_slice
            .rfind("\"ts\"")
            .and_then(|p| {
                let s = &header_slice[p + 4..];
                let colon = s.find(':')?;
                let num_str: String = s[colon + 1..]
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                num_str.parse::<u64>().ok()
            })
            .unwrap_or(now);

        let after = &slice[pos + hpos + 6..];
        let colon = after.find(':').ok_or("missing hash colon")?;
        let val_start = after[colon + 1..].find('"').ok_or("missing hash quote")?;
        let after_q = &after[colon + 1 + val_start + 1..];
        let val_end = after_q.find('"').ok_or("unterminated hash quote")?;
        let hash = biohash_from_hex(&after_q[..val_end])?;
        result.push((ts, hash));
        pos += hpos + 6 + colon + 1 + val_start + 1 + val_end + 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_v3_profile_json() {
        let mut bank = ProfileBank::new_empty().unwrap();
        bank.ir_anchor.push((1000, [1, 2, 3, 4, 5, 6, 7, 8]));
        bank.rgb_anchor.push((1001, [8, 7, 6, 5, 4, 3, 2, 1]));
        let bytes = bank.to_v3_bytes();
        let text = std::str::from_utf8(&bytes).unwrap();
        let parsed = ProfileBank::from_v3_str(text, true).unwrap();
        assert_eq!(parsed.salt, bank.salt);
        assert_eq!(parsed.ir_anchor, bank.ir_anchor);
        assert_eq!(parsed.rgb_anchor, bank.rgb_anchor);
    }

    #[test]
    fn adaptive_learning_respects_anchor_gate_and_cooldown() {
        let cfg = Config::default();
        let mut bank = ProfileBank::new_empty().unwrap();
        let h = [0xAAu64; 8];
        // Fails anchor gate (0.50 < 0.62)
        assert!(!bank.try_adaptive_update(&cfg, &h, &h, 0.50, 0.50, 0.50, 0.50, 1000));
        // Passes anchor gate + novelty gate
        assert!(bank.try_adaptive_update(&cfg, &h, &h, 0.70, 0.72, 0.70, 0.72, 1000));
        assert_eq!(bank.ir_adaptive.len(), 1);
        assert_eq!(bank.rgb_adaptive.len(), 1);
        // Blocked by cooldown (1010 - 1000 < 60)
        assert!(!bank.try_adaptive_update(&cfg, &h, &h, 0.70, 0.72, 0.70, 0.72, 1010));
        // Allowed after cooldown
        assert!(bank.try_adaptive_update(&cfg, &h, &h, 0.70, 0.72, 0.70, 0.72, 1070));
        assert_eq!(bank.ir_adaptive.len(), 2);
    }
}

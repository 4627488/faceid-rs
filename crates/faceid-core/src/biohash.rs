//! ISO/IEC 24745 Irreversible & Cancelable BioHashing (512-bit Sign Random Projection / SimHash)
//! + Volatile Memory Zeroization.

use std::fs::File;
use std::io::Read;
use std::sync::atomic::{Ordering, compiler_fence};

use crate::EMBEDDING_DIM;

/// 512-bit irreversible binary biometric template (64 bytes).
pub type BioHash = [u64; 8];

/// Overwrite bytes with zeros using volatile writes so the compiler cannot optimize it away.
pub fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0u8) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub fn zeroize_f32(buf: &mut [f32]) {
    for v in buf.iter_mut() {
        unsafe { std::ptr::write_volatile(v, 0.0f32) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub fn zeroize_u64(buf: &mut [u64]) {
    for v in buf.iter_mut() {
        unsafe { std::ptr::write_volatile(v, 0u64) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Generate a fresh 256-bit cryptographically random salt from `/dev/urandom`.
/// Rotating this salt immediately revokes all previously generated BioHash templates.
pub fn generate_salt() -> Result<[u8; 32], String> {
    let mut salt = [0u8; 32];
    let mut f = File::open("/dev/urandom").map_err(|e| format!("open /dev/urandom failed: {e}"))?;
    f.read_exact(&mut salt)
        .map_err(|e| format!("read /dev/urandom failed: {e}"))?;
    Ok(salt)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return Err("odd hex length".to_string());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for i in (0..bytes.len()).step_by(2) {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err("invalid hex char".to_string()),
    }
}

pub fn biohash_to_hex(h: &BioHash) -> String {
    let mut bytes = [0u8; 64];
    for i in 0..8 {
        bytes[i * 8..(i + 1) * 8].copy_from_slice(&h[i].to_le_bytes());
    }
    let s = hex_encode(&bytes);
    zeroize_bytes(&mut bytes);
    s
}

pub fn biohash_from_hex(s: &str) -> Result<BioHash, String> {
    let mut bytes = hex_decode(s)?;
    if bytes.len() != 64 {
        zeroize_bytes(&mut bytes);
        return Err(format!("invalid BioHash length {} (expected 64 bytes)", bytes.len()));
    }
    let mut h = [0u64; 8];
    for i in 0..8 {
        h[i] = u64::from_le_bytes(bytes[i * 8..(i + 1) * 8].try_into().unwrap());
    }
    zeroize_bytes(&mut bytes);
    Ok(h)
}

struct Xoshiro256 {
    s: [u64; 4],
}

impl Xoshiro256 {
    fn from_salt(salt: &[u8; 32]) -> Self {
        let mut s = [0u64; 4];
        for i in 0..4 {
            let v = u64::from_le_bytes(salt[i * 8..(i + 1) * 8].try_into().unwrap());
            s[i] = splitmix64(v ^ (0x9E3779B97F4A7C15u64.wrapping_mul((i as u64) + 1)));
        }
        if s == [0, 0, 0, 0] {
            s[0] = 0xD1B54A32D192ED03;
        }
        Self { s }
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let result = (self.s[1].wrapping_mul(5)).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    #[inline]
    fn next_gauss_pair(&mut self) -> (f64, f64) {
        let u1 = ((self.next_u64() >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0);
        let u2 = ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64);
        let r = (-2.0 * u1.ln()).sqrt();
        let theta = 2.0 * std::f64::consts::PI * u2;
        (r * theta.cos(), r * theta.sin())
    }
}

impl Drop for Xoshiro256 {
    fn drop(&mut self) {
        zeroize_u64(&mut self.s);
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

/// Project a 512D unit vector into an irreversible 512-bit binary BioHash using `salt`.
/// Streams random Gaussian hyperplanes on the fly so no projection matrix lingers in RAM.
pub fn compute_biohash(emb: &[f32; EMBEDDING_DIM], salt: &[u8; 32]) -> BioHash {
    let mut rng = Xoshiro256::from_salt(salt);
    let mut hash = [0u64; 8];
    for bit_idx in 0..512usize {
        let mut dot = 0.0f64;
        let mut j = 0usize;
        while j < EMBEDDING_DIM {
            let (g0, g1) = rng.next_gauss_pair();
            dot += (emb[j] as f64) * g0 + (emb[j + 1] as f64) * g1;
            j += 2;
        }
        if dot >= 0.0 {
            hash[bit_idx / 64] |= 1u64 << (bit_idx % 64);
        }
    }
    hash
}

/// Charikar's SimHash unbiased cosine estimator from 512-bit Hamming distance:
///   cos(theta) ≈ cos(pi * hamming_distance / 512)
#[inline]
pub fn biohash_cosine_sim(a: &BioHash, b: &BioHash) -> f32 {
    let mut hamming = 0u32;
    for i in 0..8 {
        hamming += (a[i] ^ b[i]).count_ones();
    }
    let angle = std::f64::consts::PI * (hamming as f64) / 512.0;
    angle.cos() as f32
}

pub fn max_biohash_similarity(known: &[BioHash], probe: &BioHash) -> f32 {
    let mut best = -1.0f32;
    for k in known {
        let s = biohash_cosine_sim(k, probe);
        if s > best {
            best = s;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_vec(seed: u64) -> [f32; EMBEDDING_DIM] {
        let mut v = [0.0f32; EMBEDDING_DIM];
        let mut x = seed;
        let mut sum_sq = 0.0f64;
        for slot in &mut v {
            x = splitmix64(x);
            let f = ((x >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0;
            *slot = f as f32;
            sum_sq += f * f;
        }
        let inv = (1.0 / sum_sq.sqrt()) as f32;
        for slot in &mut v {
            *slot *= inv;
        }
        v
    }

    #[test]
    fn identical_vectors_have_unit_similarity() {
        let salt = [0x42u8; 32];
        let v = unit_vec(12345);
        let h1 = compute_biohash(&v, &salt);
        let h2 = compute_biohash(&v, &salt);
        assert_eq!(h1, h2);
        assert!((biohash_cosine_sim(&h1, &h2) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cancelable_salt_rotation_unlinks_templates() {
        let v = unit_vec(999);
        let h_old = compute_biohash(&v, &[0x11u8; 32]);
        let h_new = compute_biohash(&v, &[0x22u8; 32]);
        let cross = biohash_cosine_sim(&h_old, &h_new).abs();
        assert!(cross < 0.25, "rotated salt should unlink templates, got {cross}");
    }

    #[test]
    fn simhash_preserves_cosine_geometry() {
        let salt = [0x77u8; 32];
        let a = unit_vec(1);
        let b = unit_vec(2);
        let mut mix = [0.0f32; EMBEDDING_DIM];
        let mut sum_sq = 0.0f64;
        for i in 0..EMBEDDING_DIM {
            mix[i] = 0.75 * a[i] + 0.66 * b[i];
            sum_sq += (mix[i] as f64) * (mix[i] as f64);
        }
        let inv = (1.0 / sum_sq.sqrt()) as f32;
        for x in &mut mix {
            *x *= inv;
        }
        let true_cos: f32 = a.iter().zip(mix.iter()).map(|(x, y)| x * y).sum();
        let est_cos = biohash_cosine_sim(&compute_biohash(&a, &salt), &compute_biohash(&mix, &salt));
        assert!(
            (true_cos - est_cos).abs() < 0.12,
            "true_cos={true_cos:.3}, est_cos={est_cos:.3}"
        );
    }

    #[test]
    fn hex_roundtrip_and_zeroize() {
        let mut h = compute_biohash(&unit_vec(7), &[0xABu8; 32]);
        let hex = biohash_to_hex(&h);
        assert_eq!(hex.len(), 128);
        assert_eq!(biohash_from_hex(&hex).unwrap(), h);
        zeroize_u64(&mut h);
        assert_eq!(h, [0u64; 8]);
    }
}

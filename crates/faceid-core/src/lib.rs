//! Core biometric template protection, configuration, and anti-drift adaptive learning.
//!
//! Zero external crate dependencies.

pub mod biohash;
pub mod config;
pub mod profile;

pub const EMBEDDING_DIM: usize = 512;

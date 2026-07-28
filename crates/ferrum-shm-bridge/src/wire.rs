//! Wire-format helpers.
//!
//! The protocol crate re-exports [`ShmSegmentMeta`] so IPC serialization
//! stays in one place. This file owns the type so the bridge stays
//! usable without depending on `ferrum-ipc-protocol` for the core data
//! shape.

use serde::{Deserialize, Serialize};

/// Payload of a `MessageType::ShmSegmentHandle` packet. Mirrors
/// [`crate::handle::ShmHandle`] with an extra monotonic `version`
/// counter so receivers can detect stale references after a `free`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShmSegmentMeta {
    pub id: String,
    pub byte_len: usize,
    pub owner_pid: u32,
    pub version: u64,
}

impl ShmSegmentMeta {
    pub fn new(id: impl Into<String>, byte_len: usize, owner_pid: u32, version: u64) -> Self {
        Self {
            id: id.into(),
            byte_len,
            owner_pid,
            version,
        }
    }
}

//! Lightweight handle returned from [`crate::ShmRegistry::alloc`] /
//! [`crate::ShmRegistry::attach`].

use serde::{Deserialize, Serialize};

/// Identifier returned to callers (and shipped over IPC). The OS id is the
/// only thing crossing the wire — receivers re-attach by string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShmHandle {
    pub id: String,
    pub byte_len: usize,
    pub owner_pid: u32,
}

impl ShmHandle {
    pub fn new(id: impl Into<String>, byte_len: usize, owner_pid: u32) -> Self {
        Self {
            id: id.into(),
            byte_len,
            owner_pid,
        }
    }
}

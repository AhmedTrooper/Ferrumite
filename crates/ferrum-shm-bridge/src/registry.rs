//! `ShmRegistry` — process-local map of allocated SHM segments keyed by OS id.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dashmap::DashMap;
use ferrum_shm::{FerrumShm, ShmState};
use parking_lot::Mutex;
use uuid::Uuid;

use crate::error::{ShmError, ShmResult};
use crate::handle::ShmHandle;
use crate::ops;
use crate::wire::ShmSegmentMeta;

/// Default maximum allocation size (256 MiB). Callers can override per-call
/// or via environment in a future revision; this is just a sanity cap.
pub const DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Tracks an allocated segment so we know who created it (pid, version, creator label for ACL).
struct SegmentRecord {
    shm: Arc<FerrumShm>,
    byte_len: usize,
    owner_pid: u32,
    version: u64,
    creator: String,
}

/// Process-local registry. `Send + Sync` because `DashMap` and
/// `parking_lot::Mutex` are.
pub struct ShmRegistry {
    segments: DashMap<String, SegmentRecord>,
    next_version: AtomicU64,
    /// Cap applied to `alloc`. Configurable so tests can shrink it.
    max_bytes: Mutex<usize>,
}

impl ShmRegistry {
    pub fn new() -> Self {
        Self {
            segments: DashMap::new(),
            next_version: AtomicU64::new(1),
            max_bytes: Mutex::new(DEFAULT_MAX_BYTES),
        }
    }

    /// Override the maximum allocation cap. Returns the previous value.
    pub fn set_max_bytes(&self, max: usize) -> usize {
        let mut guard = self.max_bytes.lock();
        let prev = *guard;
        *guard = max;
        prev
    }

    pub fn max_bytes(&self) -> usize {
        *self.max_bytes.lock()
    }

    pub fn alloc(&self, byte_len: usize) -> ShmResult<ShmHandle> {
        self.alloc_for("unknown", byte_len)
    }

    /// P-29: alloc with creator label for ACL (window label or plugin id).
    pub fn alloc_for(&self, creator: &str, byte_len: usize) -> ShmResult<ShmHandle> {
        if byte_len == 0 {
            return Err(ShmError::InvalidArgument("byte_len must be > 0".into()));
        }
        let cap = self.max_bytes();
        if byte_len > cap {
            return Err(ShmError::TooLarge(byte_len, cap));
        }

        let id = generate_unique_id();
        if self.segments.contains_key(&id) {
            return Err(ShmError::AlreadyExists(id.clone()));
        }

        let shm = FerrumShm::create(&id, byte_len).map_err(|e| ShmError::Backend(e.to_string()))?;
        shm.set_state(ShmState::Idle);
        let owner_pid = std::process::id();

        let version = self.next_version.fetch_add(1, Ordering::Relaxed);
        self.segments.insert(
            id.clone(),
            SegmentRecord {
                shm: Arc::new(shm),
                byte_len,
                owner_pid,
                version,
                creator: creator.to_string(),
            },
        );

        Ok(ShmHandle::new(id, byte_len, owner_pid))
    }

    /// Attach to an already-existing segment by OS id. Used by the
    /// consumer side of a `share`. Adds a record to the registry so
    /// subsequent `read` / `free` work.
    pub fn attach(&self, os_id: &str) -> ShmResult<ShmHandle> {
        if let Some(rec) = self.segments.get(os_id) {
            return Ok(ShmHandle::new(os_id, rec.byte_len, rec.owner_pid));
        }
        // `ferrum_shm` does not re-export the underlying `ShmemError`
        // variants, so we sniff the formatted message for the two
        // well-known failure modes that mean "no such segment" and map
        // everything else to a generic backend error.
        let shm = FerrumShm::attach(os_id).map_err(|e| {
            let msg = e.to_string().to_lowercase();
            let looks_like_missing = msg.contains("not found")
                || msg.contains("no such file")
                || msg.contains("os error 2")  // ENOENT on Linux/macOS
                || msg.contains("2 (")         // "(OS error 2)" Windows phrasing
                || msg.contains("filenotfound");
            if looks_like_missing {
                ShmError::NotFound(os_id.into())
            } else {
                ShmError::Backend(e.to_string())
            }
        })?;
        // We don't know the byte_len the original creator used without
        // looking it up; ferrum_shm stashes the size minus the state byte.
        let byte_len = shm.as_slice().len();
        let owner_pid = 0; // not meaningful for an attached consumer
        let version = self.next_version.fetch_add(1, Ordering::Relaxed);
        self.segments.insert(
            os_id.to_string(),
            SegmentRecord {
                shm: Arc::new(shm),
                byte_len,
                owner_pid,
                version,
                creator: "attached".to_string(),
            },
        );
        Ok(ShmHandle::new(os_id, byte_len, owner_pid))
    }

    pub fn write(&self, id: &str, offset: usize, bytes: &[u8]) -> ShmResult<()> {
        let rec = self
            .segments
            .get(id)
            .ok_or_else(|| ShmError::NotFound(id.to_string()))?;
        ops::write_into(&rec.shm, offset, bytes)
    }

    /// P-29: check ACL — currently permissive (all creators can read/write),
    /// but creator is tracked for future window/plugin isolation. Free on
    /// window destroy will use `free_all_for_creator`.
    pub fn check_access(&self, _id: &str, _requester: &str) -> bool {
        true
    }

    pub fn read(&self, id: &str, offset: usize, len: usize) -> ShmResult<Vec<u8>> {
        let rec = self
            .segments
            .get(id)
            .ok_or_else(|| ShmError::NotFound(id.to_string()))?;
        ops::read_from(&rec.shm, offset, len)
    }

    /// Helper for P-29: free all segments owned by a creator (window/plugin).
    pub fn free_all_for_creator(&self, creator: &str) -> usize {
        let mut freed = 0;
        self.segments.retain(|_, rec| {
            if rec.creator == creator {
                freed += 1;
                false
            } else {
                true
            }
        });
        freed
    }

    pub fn share(&self, id: &str) -> ShmResult<ShmSegmentMeta> {
        let rec = self
            .segments
            .get(id)
            .ok_or_else(|| ShmError::NotFound(id.to_string()))?;
        Ok(ShmSegmentMeta::new(
            id,
            rec.byte_len,
            rec.owner_pid,
            rec.version,
        ))
    }

    pub fn free(&self, id: &str) -> ShmResult<()> {
        let prev = self.segments.remove(id);
        match prev {
            Some(_) => {
                let _ = FerrumShm::unlink_os_id(id);
                Ok(())
            }
            None => Err(ShmError::NotFound(id.to_string())),
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.segments.contains_key(id)
    }

    pub fn len(&self) -> usize {
        self.segments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }
}

impl Default for ShmRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Generate an OS-id-safe unique segment identifier. POSIX shm names cap
/// at around 255 bytes and disallow `/`, so we restrict to `[A-Za-z0-9_-]`
/// and prefix with `ferrum_shm_` for grep-ability.
fn generate_unique_id() -> String {
    format!("ferrum_shm_{}", Uuid::new_v4().simple())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_returns_handle() {
        let reg = ShmRegistry::new();
        let h = reg.alloc(64).expect("alloc");
        assert_eq!(h.byte_len, 64);
        assert!(reg.contains(&h.id));
    }

    #[test]
    fn write_then_read_roundtrip() {
        let reg = ShmRegistry::new();
        let h = reg.alloc(64).expect("alloc");
        let payload = b"hello shm";
        reg.write(&h.id, 0, payload).expect("write");
        let out = reg.read(&h.id, 0, payload.len()).expect("read");
        assert_eq!(out, payload);
    }

    #[test]
    fn free_removes_segment() {
        let reg = ShmRegistry::new();
        let h = reg.alloc(64).expect("alloc");
        assert!(reg.contains(&h.id));
        reg.free(&h.id).expect("free");
        assert!(!reg.contains(&h.id));
        assert!(matches!(reg.free(&h.id), Err(ShmError::NotFound(_))));
    }

    #[test]
    fn write_out_of_range_rejected() {
        let reg = ShmRegistry::new();
        let h = reg.alloc(16).expect("alloc");
        let err = reg.write(&h.id, 8, &[0u8; 16]).unwrap_err();
        assert!(matches!(err, ShmError::OutOfRange(24, 16)));
    }

    #[test]
    fn read_out_of_range_rejected() {
        let reg = ShmRegistry::new();
        let h = reg.alloc(16).expect("alloc");
        let err = reg.read(&h.id, 0, 32).unwrap_err();
        assert!(matches!(err, ShmError::OutOfRange(32, 16)));
    }

    #[test]
    fn alloc_too_large_rejected() {
        let reg = ShmRegistry::new();
        reg.set_max_bytes(64);
        let err = reg.alloc(128).unwrap_err();
        assert!(matches!(err, ShmError::TooLarge(128, 64)));
    }

    #[test]
    fn alloc_zero_rejected() {
        let reg = ShmRegistry::new();
        let err = reg.alloc(0).unwrap_err();
        assert!(matches!(err, ShmError::InvalidArgument(_)));
    }

    #[test]
    fn attach_unknown_id_returns_not_found() {
        let reg = ShmRegistry::new();
        let err = reg.attach("ferrum_shm_does_not_exist_xyz").unwrap_err();
        assert!(matches!(err, ShmError::NotFound(_)));
    }
}

//! Pure operations on a [`FerrumShm`] slice — no registry state, no
//! alloc/attach. Kept separate so unit tests can hammer them without
//! standing up the registry.

use std::sync::Arc;

use ferrum_shm::FerrumShm;

use crate::error::{ShmError, ShmResult};

/// Write `bytes` at `offset` of the segment. Validates bounds against
/// the segment's actual slice length before copying.
pub fn write_into(shm: &Arc<FerrumShm>, offset: usize, bytes: &[u8]) -> ShmResult<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let slice = shm.as_slice();
    let end = offset
        .checked_add(bytes.len())
        .ok_or_else(|| ShmError::InvalidArgument("offset+len overflows usize".into()))?;
    if end > slice.len() {
        return Err(ShmError::OutOfRange(end, slice.len()));
    }
    // SAFETY: we just bounds-checked against the live segment size, and
    // the segment outlives this call (Arc).
    unsafe {
        let dst = shm.as_mut_slice().as_mut_ptr().add(offset);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
    }
    Ok(())
}

/// Copy `len` bytes starting at `offset` out of the segment into a
/// freshly allocated `Vec<u8>`.
pub fn read_from(shm: &Arc<FerrumShm>, offset: usize, len: usize) -> ShmResult<Vec<u8>> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let slice = shm.as_slice();
    let end = offset
        .checked_add(len)
        .ok_or_else(|| ShmError::InvalidArgument("offset+len overflows usize".into()))?;
    if end > slice.len() {
        return Err(ShmError::OutOfRange(end, slice.len()));
    }
    Ok(slice[offset..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_shm::{FerrumShm, ShmState};

    fn fresh(id: &str, size: usize) -> Arc<FerrumShm> {
        // Best-effort cleanup so re-runs with the same id succeed.
        let _ = FerrumShm::unlink_os_id(id);
        let s = FerrumShm::create(id, size).expect("create");
        s.set_state(ShmState::Idle);
        Arc::new(s)
    }

    #[test]
    fn write_then_read() {
        let id = "ferrum_shm_ops_test_wr";
        let _ = FerrumShm::unlink_os_id(id);
        let shm = fresh(id, 32);
        write_into(&shm, 0, b"abc").unwrap();
        assert_eq!(read_from(&shm, 0, 3).unwrap(), b"abc".to_vec());
        let _ = FerrumShm::unlink_os_id(id);
    }

    #[test]
    fn write_at_offset() {
        let id = "ferrum_shm_ops_test_offset";
        let _ = FerrumShm::unlink_os_id(id);
        let shm = fresh(id, 16);
        write_into(&shm, 8, b"hi").unwrap();
        assert_eq!(read_from(&shm, 8, 2).unwrap(), b"hi".to_vec());
        let _ = FerrumShm::unlink_os_id(id);
    }

    #[test]
    fn empty_write_is_noop() {
        let id = "ferrum_shm_ops_test_empty";
        let _ = FerrumShm::unlink_os_id(id);
        let shm = fresh(id, 16);
        write_into(&shm, 0, &[]).unwrap();
        let _ = FerrumShm::unlink_os_id(id);
    }

    #[test]
    fn empty_read_is_empty() {
        let id = "ferrum_shm_ops_test_empty_read";
        let _ = FerrumShm::unlink_os_id(id);
        let shm = fresh(id, 16);
        let out = read_from(&shm, 0, 0).unwrap();
        assert!(out.is_empty());
        let _ = FerrumShm::unlink_os_id(id);
    }
}
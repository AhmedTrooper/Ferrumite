// Inside /crates/ferrum-shm/src/lib.rs

use shared_memory::{Shmem, ShmemConf, ShmemError};
use std::sync::atomic::{AtomicU8, Ordering};

// tracks which process currently has permission to read or write the memory buffer
#[repr(u8)]
pub enum ShmState {
    Idle = 0,
    Writing = 1,
    ReadyToRead = 2,
}

// tags what kind of data goes through this segment to ensure processes handle it correctly
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShmSegmentType {
    /// Main → Renderer: Configuration updates, window state
    ConfigUpdate,
    /// Renderer → GPU: Rendered frame buffer for compositing
    FrameBuffer {
        width: u32,
        height: u32,
        stride: u32,
    },
    /// GPU → Renderer: Composited result for pixel readback (headless mode)
    CompositeResult,
}

// bundles the raw shared memory with its type tag to create a typed IPC channel
pub struct ShmChannel {
    pub segment_type: ShmSegmentType,
    pub segment: FerrumShm,
}

impl ShmChannel {
    pub fn create(
        os_handle_id: &str,
        segment_type: ShmSegmentType,
        size: usize,
    ) -> Result<Self, ShmemError> {
        let segment = FerrumShm::create(os_handle_id, size)?;
        Ok(Self {
            segment_type,
            segment,
        })
    }

    pub fn attach(os_handle_id: &str, segment_type: ShmSegmentType) -> Result<Self, ShmemError> {
        let segment = FerrumShm::attach(os_handle_id)?;
        Ok(Self {
            segment_type,
            segment,
        })
    }
}

// wraps OS shared memory to let us send data between processes without copying it
pub struct FerrumShm {
    shmem: Shmem,
}

unsafe impl Send for FerrumShm {}
unsafe impl Sync for FerrumShm {}

impl FerrumShm {
    // allocates a new shared memory block in the OS for the other process to attach to
    pub fn create(os_handle_id: &str, size: usize) -> Result<Self, ShmemError> {
        // We add 1 explicit byte to the head of the allocation buffer to act as our atomic memory fence synchronization lock
        let total_size = size + 1;

        let shmem = ShmemConf::new()
            .size(total_size)
            .os_id(os_handle_id)
            .create()?;

        Ok(Self { shmem })
    }

    // connects to a shared memory block that the main process already created
    pub fn attach(os_handle_id: &str) -> Result<Self, ShmemError> {
        let shmem = ShmemConf::new().os_id(os_handle_id).open()?;

        Ok(Self { shmem })
    }

    /// Unlinks the underlying OS-level shared memory object so a subsequent
    /// `create` with the same `os_handle_id` can succeed. Safe to call when the
    /// segment does not exist (returns Ok). The Shmem itself stays usable in
    /// the meantime; only the global name is removed.
    pub fn unlink_os_id(os_handle_id: &str) -> std::io::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        unsafe {
            let name = std::ffi::CString::new(os_handle_id)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
            // Return value of shm_unlink: -1 on error, 0 on success. The
            // segment may not exist if the producer already closed; not an
            // error condition for our use case.
            let _ = libc::shm_unlink(name.as_ptr());
            Ok(())
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            // Windows uses CreateFileMapping handles, not POSIX names.
            // Ownership model: On Windows, shared memory mappings are reference-counted
            // by the OS kernel. The mapping is automatically destroyed when the last
            // handle (i.e., the last `Shmem` instance) is closed (dropped).
            // No explicit unlink operation is required or supported by the OS.
            // As long as all instances are properly dropped, no leaks will occur,
            // and the `os_handle_id` will be immediately available for reuse.
            let _ = os_handle_id;
            Ok(())
        }
    }

    // returns the string identifier so we can share it with other processes
    #[inline]
    pub fn get_os_id(&self) -> &str {
        self.shmem.get_os_id()
    }

    // returns a read-only slice of the data, skipping the first byte which we reserve for atomic state
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        unsafe { &self.shmem.as_slice()[1..] }
    }

    /// Copies bytes into the payload at `offset`.
    ///
    /// # Safety
    ///
    /// The caller must ensure exclusive logical access to the destination
    /// range and prevent concurrent reads or writes through other mappings.
    #[inline]
    pub unsafe fn write_unchecked(&self, offset: usize, bytes: &[u8]) {
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.shmem.as_ptr().add(1 + offset),
                bytes.len(),
            )
        }
    }

    // writes to the first byte to signal memory availability to the other process
    #[inline]
    pub fn set_state(&self, state: ShmState) {
        let atomic_lock = unsafe { &*(self.shmem.as_ptr() as *const AtomicU8) };
        atomic_lock.store(state as u8, Ordering::Release);
    }

    // reads the first byte to check if the other process has finished writing data
    #[inline]
    pub fn get_state(&self) -> u8 {
        let atomic_lock = unsafe { &*(self.shmem.as_ptr() as *const AtomicU8) };
        atomic_lock.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shared_memory_atomic_state_and_slice_boundaries() {
        let unique_shm_id = "ferrum_test_shm_segment";
        let allocation_size = 1024;

        // Cleanup before test in case it failed previously
        let _ = FerrumShm::unlink_os_id(unique_shm_id);

        // 1. Initialize the master segment layout
        let master_shm = FerrumShm::create(unique_shm_id, allocation_size).unwrap();
        master_shm.set_state(ShmState::Idle);
        assert_eq!(master_shm.get_state(), 0);

        // 2. Attach a secondary mirror process mapping context
        let client_shm = FerrumShm::attach(unique_shm_id).unwrap();
        assert_eq!(client_shm.get_state(), 0);

        // 3. Mutate bytes via unsafe mapping pointers directly on client boundary
        unsafe {
            client_shm.write_unchecked(0, &[0xAA]);
            client_shm.write_unchecked(1023, &[0xFF]);
        }

        // 4. Force synchronization update notification transitions
        client_shm.set_state(ShmState::ReadyToRead);

        // 5. Read modifications instantaneously out of master without allocating data copies
        assert_eq!(master_shm.get_state(), 2);
        let master_buffer = master_shm.as_slice();
        assert_eq!(master_buffer[0], 0xAA);
        assert_eq!(master_buffer[1023], 0xFF);

        // Cleanup after test
        drop(client_shm);
        drop(master_shm);
        let _ = FerrumShm::unlink_os_id(unique_shm_id);
    }

    #[test]
    fn test_shm_lifecycle_reuse() {
        // This test proves that once all instances of a shared memory segment are dropped,
        // the OS handle is correctly released, and the same name can be safely reused.
        // On Windows, this relies on kernel reference counting. On Unix, it relies on unlink.
        let unique_shm_id = "ferrum_test_shm_reuse";
        let allocation_size = 512;

        // Cleanup before test
        let _ = FerrumShm::unlink_os_id(unique_shm_id);

        // First creation
        let shm1 = FerrumShm::create(unique_shm_id, allocation_size).unwrap();
        shm1.set_state(ShmState::ReadyToRead);
        assert_eq!(shm1.get_state(), 2);

        // Drop the segment to release all handles
        drop(shm1);

        // Attempt explicit unlink (a no-op on Windows, but required on Unix to remove namespace entry)
        let _ = FerrumShm::unlink_os_id(unique_shm_id);

        // Second creation with the identical identifier
        // If handles were leaked or not released properly, this might fail or map to old data.
        let shm2 = FerrumShm::create(unique_shm_id, allocation_size).unwrap();

        // Since it's a new allocation, the state should default to 0 (Idle)
        assert_eq!(shm2.get_state(), 0);

        drop(shm2);
        let _ = FerrumShm::unlink_os_id(unique_shm_id);
    }
}

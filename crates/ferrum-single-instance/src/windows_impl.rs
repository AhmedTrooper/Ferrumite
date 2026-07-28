//! Windows implementation of the platform-level lock.
//!
//! Uses `CreateMutexExW` with a name derived from the bundle id. The
//! mutex is automatically released when the holding process exits
//! (even on crash). To pass the per-instance metadata (the IPC
//! channel name + pid) to secondaries, we use a sidecar file under
//! `%LOCALAPPDATA%\Ferrumite\<bundle_id>\meta.json`. The mutex is the
//! authoritative lock; the file is best-effort metadata.

use std::fs::{File, OpenOptions};
use std::io::{Error as IoError, Write};
use std::path::PathBuf;

use thiserror::Error;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexExW;
use windows::core::PCWSTR;

#[derive(Debug, Error)]
pub enum PlatformLockError {
    #[error("lock already held by another instance")]
    AlreadyHeld,
    #[error("io error: {0}")]
    Io(String),
    #[error("windows api error: {0}")]
    Win32(String),
}

/// The opaque handle that keeps the mutex alive. Drop closes.
pub struct PlatformLock {
    handle: HANDLE,
    _path: PathBuf,
}

pub fn lock_path(bundle_id: &str) -> PathBuf {
    local_app_data()
        .join("Ferrumite")
        .join(sanitize(bundle_id))
        .join("instance.lock")
}

pub fn meta_path(bundle_id: &str) -> PathBuf {
    local_app_data()
        .join("Ferrumite")
        .join(sanitize(bundle_id))
        .join("instance.meta.json")
}

pub fn try_acquire(
    path: &std::path::Path,
    bundle_id: &str,
) -> Result<PlatformLock, PlatformLockError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io)?;
    }
    // We always create the file — secondaries use its presence as a
    // hint that a primary existed recently. Mutex is still the lock.
    if let Some(parent) = path.parent() {
        let _ = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(parent.join("instance.lock"));
    }

    let name = format!("Global\\Ferrumite.{}", sanitize(bundle_id));
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();

    // SAFETY: name is a valid null-terminated UTF-16 string.
    let handle = unsafe {
        CreateMutexExW(
            None,
            PCWSTR(wide.as_ptr()),
            0,
            windows::Win32::System::Threading::MUTEX_ACCESS_MASK(0x1F0001), // MUTEX_ALL_ACCESS
        )
    }
    .map_err(|e| PlatformLockError::Win32(format!("{e}")))?;

    // Detect if we lost the race.
    let last_err = unsafe { windows::Win32::Foundation::GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        // We didn't actually get the lock — close and report.
        unsafe {
            let _ = CloseHandle(handle);
        }
        return Err(PlatformLockError::AlreadyHeld);
    }

    // Write the meta file with our pid so a (crash-recovered) watcher
    // can attribute the lock to a process.
    if let Ok(mut f) = File::create(path) {
        let _ = writeln!(f, "pid={}", std::process::id());
    }

    Ok(PlatformLock {
        handle,
        _path: path.to_path_buf(),
    })
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn sanitize(bundle_id: &str) -> String {
    bundle_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn map_io(e: IoError) -> PlatformLockError {
    PlatformLockError::Io(e.to_string())
}

impl Drop for PlatformLock {
    fn drop(&mut self) {
        // SAFETY: handle was returned by CreateMutexExW and we own it.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_path_is_stable() {
        let a = lock_path("com.ferrumite.app");
        let b = lock_path("com.ferrumite.app");
        assert_eq!(a, b);
        assert!(a.ends_with("Ferrumite/com.ferrumite.app/instance.lock"));
    }
}

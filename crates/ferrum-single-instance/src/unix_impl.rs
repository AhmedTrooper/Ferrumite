//! Unix (Linux / macOS) implementation of the platform-level lock.
//!
//! Uses `flock(LOCK_EX | LOCK_NB)` on a file under
//! `${XDG_RUNTIME_DIR:-/tmp}/ferrumite/<bundle_id>.lock` on Linux and
//! `$HOME/Library/Application Support/Ferrumite/<bundle_id>/lock` on
//! macOS. The lock file holds the descriptor; the sidecar `.meta.json`
//! records `{ pid, channel_name }` for secondaries.

use std::fs::{File, OpenOptions};
use std::io::{Error as IoError, ErrorKind};
use std::os::fd::AsRawFd;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformLockError {
    #[error("lock already held by another instance")]
    AlreadyHeld,
    #[error("io error: {0}")]
    Io(String),
}

/// The opaque handle that keeps the lock alive. Drop releases.
pub struct PlatformLock {
    #[allow(dead_code)]
    file: File,
    _path: PathBuf,
}

pub fn lock_path(bundle_id: &str) -> PathBuf {
    let dir = runtime_dir().join("ferrumite");
    let safe = sanitize(bundle_id);
    dir.join(format!("{}.lock", safe))
}

pub fn meta_path(bundle_id: &str) -> PathBuf {
    let dir = runtime_dir().join("ferrumite");
    let safe = sanitize(bundle_id);
    dir.join(format!("{}.meta.json", safe))
}

pub fn try_acquire(
    path: &std::path::Path,
    _bundle_id: &str,
) -> Result<PlatformLock, PlatformLockError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(map_io)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(map_io)?;
    // flock is mandatory/advise-style on Linux and BSD; on macOS it's
    // also advisory but unique per file descriptor so we MUST keep the
    // FD alive until we're done.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let err = IoError::last_os_error();
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) || err.raw_os_error() == Some(libc::EAGAIN)
        {
            return Err(PlatformLockError::AlreadyHeld);
        }
        return Err(PlatformLockError::Io(format!("flock: {err}")));
    }
    Ok(PlatformLock {
        file,
        _path: path.to_path_buf(),
    })
}

fn runtime_dir() -> PathBuf {
    // 1. XDG_RUNTIME_DIR (Linux only) — user-scoped, tmpfs, auto-cleaned
    //    on logout. Perfect for our lock files.
    // 2. APPDATA on Windows is handled in windows_impl.rs; here we fall
    //    through to TMPDIR / HOME.
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(dir) = std::env::var_os("TMPDIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home);
        // macOS layout uses Library/Application Support; Linux falls
        // back to .cache (XDG_CACHE_HOME).
        #[cfg(target_os = "macos")]
        {
            return p.join("Library/Application Support");
        }
        #[cfg(not(target_os = "macos"))]
        {
            if let Some(cache) = std::env::var_os("XDG_CACHE_HOME") {
                if !cache.is_empty() {
                    return PathBuf::from(cache);
                }
            }
            return p.join(".cache");
        }
    }
    PathBuf::from("/tmp")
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
    match e.kind() {
        ErrorKind::AlreadyExists => PlatformLockError::AlreadyHeld,
        _ => PlatformLockError::Io(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_path_is_stable_per_bundle_id() {
        let a = lock_path("com.ferrumite.app");
        let b = lock_path("com.ferrumite.app");
        assert_eq!(a, b);
        assert!(a.ends_with("ferrumite/com.ferrumite.app.lock"));
    }

    #[test]
    fn sanitize_rejects_path_separators() {
        assert_eq!(sanitize("a/b"), "a_b");
        assert_eq!(sanitize("com.foo-bar.baz"), "com.foo-bar.baz");
    }

    #[test]
    fn second_acquire_fails() {
        let tmp = std::env::temp_dir().join(format!(
            "ferrumite-test-{}-{}",
            std::process::id(),
            chrono_like()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let lock = tmp.join("test.lock");
        let _g1 = try_acquire(&lock, "test").expect("first");
        let g2 = try_acquire(&lock, "test");
        assert!(matches!(g2, Err(PlatformLockError::AlreadyHeld)));
        // Clean up.
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn chrono_like() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }
}

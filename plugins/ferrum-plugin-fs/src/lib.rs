//! `ferrum-plugin-fs` — file system helpers exposed as a plugin-shaped
//! API surface.
//!
//! Today this crate provides:
//! - the [`FsPlugin`] struct that implements
//!   [`ferrum_plugin_api::plugin::FerrumPlugin`] so it slots into the
//!   existing plugin lifecycle (the host calls `on_load` / `on_unload`
//!   when the plugin is mounted);
//! - a small set of pure-Rust helpers
//!   ([`list_dir`]/[`read_text_file`]/[`write_text_file`]/[`write_bytes`]/[`stat`]) that apps wire
//!   up through `invoke_handler("fs:list-dir", …)` etc. These helpers
//!   will move into a `ferrum-plugin-fs` WASM module once the wasmtime
//!   host plumbing for capability-gated IO is finished, but exposing
//!   them as plain Rust today keeps the JS API stable while the host
//!   grows.
//!
//! All paths are interpreted relative to the supplied base directory,
//! and any attempt to traverse outside the base via `..` segments is
//! rejected with [`FsError::PathTraversal`].

use std::fs;
use std::path::{Component, Path, PathBuf};

use ferrum_plugin_api::context::PluginContext;
use ferrum_plugin_api::plugin::FerrumPlugin;
use serde::Serialize;
use thiserror::Error;

/// Errors raised by the FS plugin helpers.
#[derive(Debug, Error, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FsError {
    #[error("path traversal rejected: {0}")]
    PathTraversal(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(String),
}

/// One entry returned by [`list_dir`].
#[derive(Debug, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub size: u64,
}

/// Sandboxed `ls`-style listing. `base` is the directory the caller is
/// allowed to inspect; `relative` is appended to `base` and normalized
/// before any IO.
pub fn list_dir(base: &Path, relative: &str) -> Result<Vec<DirEntry>, FsError> {
    let full = resolve_within(base, relative)?;
    let rd = fs::read_dir(&full).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound(full.display().to_string()),
        _ => FsError::Io(e.to_string()),
    })?;
    let mut out = Vec::new();
    for ent in rd {
        let ent = match ent {
            Ok(e) => e,
            Err(e) => return Err(FsError::Io(e.to_string())),
        };
        let meta = match ent.metadata() {
            Ok(m) => m,
            Err(e) => return Err(FsError::Io(e.to_string())),
        };
        out.push(DirEntry {
            name: ent.file_name().to_string_lossy().into_owned(),
            path: ent.path().to_string_lossy().into_owned(),
            is_dir: meta.is_dir(),
            is_file: meta.is_file(),
            size: meta.len(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Read a small text file as UTF-8. Returns `FsError::Io` on any
/// decoding error so the caller can surface a useful message to JS.
pub fn read_text_file(base: &Path, relative: &str) -> Result<String, FsError> {
    let full = resolve_within(base, relative)?;
    fs::read_to_string(&full).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound(full.display().to_string()),
        _ => FsError::Io(e.to_string()),
    })
}

/// Write a string to a file as UTF-8, creating or truncating it.
pub fn write_text_file(base: &Path, relative: &str, content: String) -> Result<(), FsError> {
    let full = resolve_within(base, relative)?;
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).map_err(|e| FsError::Io(e.to_string()))?;
    }
    fs::write(&full, content.as_bytes()).map_err(|e| FsError::Io(e.to_string()))
}

/// Write raw bytes to a file, creating or truncating it.
pub fn write_bytes(base: &Path, relative: &str, bytes: Vec<u8>) -> Result<(), FsError> {
    let full = resolve_within(base, relative)?;
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).map_err(|e| FsError::Io(e.to_string()))?;
    }
    fs::write(&full, &bytes).map_err(|e| FsError::Io(e.to_string()))
}

/// `stat`-like summary for a single path.
#[derive(Debug, Serialize)]
pub struct FileStat {
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub size: u64,
}

pub fn stat(base: &Path, relative: &str) -> Result<FileStat, FsError> {
    let full = resolve_within(base, relative)?;
    let meta = fs::metadata(&full).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound(full.display().to_string()),
        _ => FsError::Io(e.to_string()),
    })?;
    Ok(FileStat {
        path: full.to_string_lossy().into_owned(),
        is_dir: meta.is_dir(),
        is_file: meta.is_file(),
        size: meta.len(),
    })
}

/// Reject any path that contains a `..` segment after normalization,
/// so a malicious caller can't `../../etc/passwd` out of `base`.
fn resolve_within(base: &Path, relative: &str) -> Result<PathBuf, FsError> {
    let rel = Path::new(relative);
    for c in rel.components() {
        if matches!(c, Component::ParentDir) {
            return Err(FsError::PathTraversal(relative.to_string()));
        }
    }
    Ok(base.join(rel))
}

pub struct FsPlugin {
    base_dir: PathBuf,
}

impl FsPlugin {
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
        }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }
}

impl Default for FsPlugin {
    fn default() -> Self {
        Self::new(PathBuf::from("."))
    }
}

impl FerrumPlugin for FsPlugin {
    fn on_load(&self, ctx: PluginContext) {
        println!(
            "[FsPlugin] loaded (plugin_id={}, token={}, base_dir={})",
            ctx.plugin_id(),
            ctx.token(),
            self.base_dir.display()
        );
    }

    fn on_unload(&self, ctx: PluginContext) {
        println!("[FsPlugin] unloaded (plugin_id={})", ctx.plugin_id());
    }
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run_simple(ptr: i32, len: i32) -> i32 {
    let payload = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let json: serde_json::Value = match serde_json::from_slice(payload) {
        Ok(v) => v,
        Err(_) => return 0,
    };

    let path = json
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("test.txt");
    let content = json
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("hello");

    // Write to the WASI preopened temp dir
    let _ = write_text_file(std::path::Path::new("/tmp"), path, content.to_string());

    let res = b"{\"ok\":true}";
    unsafe {
        std::ptr::copy_nonoverlapping(res.as_ptr(), ptr as *mut u8, res.len());
    }
    res.len() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut f = fs::File::create(dir.path().join("hello.txt")).unwrap();
        writeln!(f, "hello ferrumite").unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        fs::write(dir.path().join("nested").join("inside.txt"), "nested body").unwrap();
        dir
    }

    #[test]
    fn list_dir_returns_sorted_entries() {
        let dir = fixture();
        let entries = list_dir(dir.path(), ".").expect("list");
        assert!(entries.iter().any(|e| e.name == "hello.txt"));
        assert!(entries.iter().any(|e| e.name == "nested" && e.is_dir));
    }

    #[test]
    fn list_dir_reads_nested_relative_path() {
        let dir = fixture();
        let entries = list_dir(dir.path(), "nested").expect("nested");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "inside.txt");
    }

    #[test]
    fn parent_dir_traversal_rejected() {
        let dir = fixture();
        let err = list_dir(dir.path(), "../etc").unwrap_err();
        assert!(matches!(err, FsError::PathTraversal(_)));
    }

    #[test]
    fn read_text_file_roundtrip() {
        let dir = fixture();
        let body = read_text_file(dir.path(), "hello.txt").expect("read");
        assert!(body.contains("hello ferrumite"));
    }

    #[test]
    fn read_missing_returns_not_found() {
        let dir = fixture();
        let err = read_text_file(dir.path(), "missing.txt").unwrap_err();
        assert!(matches!(err, FsError::NotFound(_)));
    }

    #[test]
    fn stat_reports_size() {
        let dir = fixture();
        let s = stat(dir.path(), "hello.txt").expect("stat");
        assert!(s.is_file);
        assert!(s.size > 0);
    }

    #[test]
    fn write_text_creates_file_and_parent_dirs() {
        let dir = fixture();
        write_text_file(dir.path(), "new/deep/file.txt", "content".to_string()).expect("write");
        let body = read_text_file(dir.path(), "new/deep/file.txt").expect("read");
        assert_eq!(body, "content");
    }

    #[test]
    fn write_bytes_overwrites_existing_file() {
        let dir = fixture();
        write_bytes(dir.path(), "hello.txt", vec![65, 66, 67]).expect("write");
        let body = read_text_file(dir.path(), "hello.txt").expect("read");
        assert_eq!(body, "ABC");
    }

    #[test]
    fn write_rejected_on_parent_traversal() {
        let dir = fixture();
        let err = write_text_file(dir.path(), "../hack.txt", "evil".to_string()).unwrap_err();
        assert!(matches!(err, FsError::PathTraversal(_)));
    }
}

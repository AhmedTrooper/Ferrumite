//! Official filesystem WASM plugin for Ferrumite.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_TEXT_READ_BYTES: u64 = 48 * 1024;
const MAX_BINARY_READ_BYTES: u64 = 12 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 128;

#[derive(Debug, Error, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum FsError {
    #[error("path is outside the plugin data directory: {0}")]
    PathTraversal(String),
    #[error("path was not found: {0}")]
    NotFound(String),
    #[error("resource exceeds the bounded plugin response limit: {0}")]
    ResourceLimit(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Deserialize)]
struct FsRequest {
    operation: String,
    #[serde(default)]
    path: String,
    content: Option<String>,
    bytes: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub size: u64,
}

#[derive(Debug, Serialize)]
pub struct FileStat {
    pub path: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub size: u64,
}

pub fn list_dir(base: &Path, relative: &str) -> Result<Vec<DirEntry>, FsError> {
    let full = resolve_existing(base, relative)?;
    let entries = fs::read_dir(&full).map_err(|error| map_io(error, &full))?;
    let mut result = Vec::new();
    for entry in entries {
        if result.len() == MAX_DIRECTORY_ENTRIES {
            return Err(FsError::ResourceLimit(format!(
                "directory contains more than {MAX_DIRECTORY_ENTRIES} entries"
            )));
        }
        let entry = entry.map_err(|error| FsError::Io(error.to_string()))?;
        let metadata = entry
            .metadata()
            .map_err(|error| FsError::Io(error.to_string()))?;
        result.push(DirEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: relative_result_path(base, &entry.path()),
            is_dir: metadata.is_dir(),
            is_file: metadata.is_file(),
            size: metadata.len(),
        });
    }
    result.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(result)
}

pub fn read_text_file(base: &Path, relative: &str) -> Result<String, FsError> {
    let full = resolve_existing(base, relative)?;
    enforce_read_limit(&full, MAX_TEXT_READ_BYTES)?;
    fs::read_to_string(&full).map_err(|error| map_io(error, &full))
}

pub fn read_bytes(base: &Path, relative: &str) -> Result<Vec<u8>, FsError> {
    let full = resolve_existing(base, relative)?;
    enforce_read_limit(&full, MAX_BINARY_READ_BYTES)?;
    fs::read(&full).map_err(|error| map_io(error, &full))
}

pub fn write_text_file(base: &Path, relative: &str, content: &str) -> Result<(), FsError> {
    write_file(base, relative, content.as_bytes())
}

pub fn write_bytes(base: &Path, relative: &str, bytes: &[u8]) -> Result<(), FsError> {
    write_file(base, relative, bytes)
}

pub fn stat(base: &Path, relative: &str) -> Result<FileStat, FsError> {
    let full = resolve_existing(base, relative)?;
    let metadata = fs::metadata(&full).map_err(|error| map_io(error, &full))?;
    Ok(FileStat {
        path: relative_result_path(base, &full),
        is_dir: metadata.is_dir(),
        is_file: metadata.is_file(),
        size: metadata.len(),
    })
}

pub fn execute(base: &Path, input: &[u8]) -> Result<serde_json::Value, FsError> {
    let request: FsRequest = serde_json::from_slice(input)
        .map_err(|error| FsError::InvalidRequest(error.to_string()))?;
    match request.operation.as_str() {
        "list" => {
            list_dir(base, &request.path).map(|entries| serde_json::json!({ "entries": entries }))
        }
        "read_text" => read_text_file(base, &request.path)
            .map(|content| serde_json::json!({ "content": content })),
        "read_bytes" => {
            read_bytes(base, &request.path).map(|bytes| serde_json::json!({ "bytes": bytes }))
        }
        "write_text" => {
            let content = request
                .content
                .ok_or_else(|| FsError::InvalidRequest("content is required".into()))?;
            write_text_file(base, &request.path, &content)
                .map(|()| serde_json::json!({ "ok": true }))
        }
        "write_bytes" => {
            let bytes = request
                .bytes
                .ok_or_else(|| FsError::InvalidRequest("bytes is required".into()))?;
            write_bytes(base, &request.path, &bytes).map(|()| serde_json::json!({ "ok": true }))
        }
        "stat" => stat(base, &request.path).map(|stat| serde_json::json!({ "stat": stat })),
        operation => Err(FsError::InvalidRequest(format!(
            "unsupported operation: {operation}"
        ))),
    }
}

fn validate_relative(relative: &str) -> Result<&Path, FsError> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(FsError::PathTraversal(relative.to_string()));
    }
    Ok(path)
}

fn canonical_base(base: &Path) -> Result<PathBuf, FsError> {
    fs::canonicalize(base).map_err(|error| map_io(error, base))
}

fn resolve_existing(base: &Path, relative: &str) -> Result<PathBuf, FsError> {
    let relative = validate_relative(relative)?;
    let base = canonical_base(base)?;
    let full = fs::canonicalize(base.join(relative))
        .map_err(|error| map_io(error, &base.join(relative)))?;
    if !full.starts_with(&base) {
        return Err(FsError::PathTraversal(relative.display().to_string()));
    }
    Ok(full)
}

fn write_file(base: &Path, relative: &str, bytes: &[u8]) -> Result<(), FsError> {
    let relative = validate_relative(relative)?;
    if relative.as_os_str().is_empty() {
        return Err(FsError::InvalidRequest("path is required".into()));
    }
    let base = canonical_base(base)?;
    let relative_parent = relative.parent().unwrap_or_else(|| Path::new(""));
    let mut parent = base.clone();
    for component in relative_parent.components() {
        parent.push(component.as_os_str());
        match fs::create_dir(&parent) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(FsError::Io(error.to_string())),
        }
        parent = fs::canonicalize(&parent).map_err(|error| map_io(error, &parent))?;
        if !parent.starts_with(&base) {
            return Err(FsError::PathTraversal(relative.display().to_string()));
        }
    }
    let file_name = relative
        .file_name()
        .ok_or_else(|| FsError::InvalidRequest("path must name a file".into()))?;
    let destination = parent.join(file_name);
    if destination.exists() {
        let canonical_destination =
            fs::canonicalize(&destination).map_err(|error| map_io(error, &destination))?;
        if !canonical_destination.starts_with(&base) {
            return Err(FsError::PathTraversal(relative.display().to_string()));
        }
    }
    fs::write(destination, bytes).map_err(|error| FsError::Io(error.to_string()))
}

fn enforce_read_limit(path: &Path, limit: u64) -> Result<(), FsError> {
    let size = fs::metadata(path)
        .map_err(|error| map_io(error, path))?
        .len();
    if size > limit {
        Err(FsError::ResourceLimit(format!(
            "file is {size} bytes; limit is {limit} bytes"
        )))
    } else {
        Ok(())
    }
}

fn relative_result_path(base: &Path, path: &Path) -> String {
    let canonical_base = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    path.strip_prefix(canonical_base)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn map_io(error: std::io::Error, path: &Path) -> FsError {
    if error.kind() == std::io::ErrorKind::NotFound {
        FsError::NotFound(path.display().to_string())
    } else {
        FsError::Io(error.to_string())
    }
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run(ptr: i32, len: i32, out_ptr: i32, out_cap: i32) -> i32 {
    let input = unsafe { std::slice::from_raw_parts(ptr as *const u8, len.max(0) as usize) };
    let base = std::env::var_os("FERRUM_APP_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    match execute(&base, input) {
        Ok(value) => write_json(out_ptr, out_cap, &value),
        Err(error) => write_json(out_ptr, out_cap, &serde_json::json!({ "error": error })),
    }
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn ferrum_alloc(len: i32) -> i32 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(0) as usize);
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr as i32
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn ferrum_dealloc(ptr: i32, len: i32) {
    if ptr > 0 && len > 0 {
        unsafe {
            drop(Vec::from_raw_parts(ptr as *mut u8, 0, len as usize));
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn write_json<T: Serialize>(ptr: i32, cap: i32, value: &T) -> i32 {
    let mut bytes = serde_json::to_vec(value)
        .unwrap_or_else(|_| b"{\"error\":{\"kind\":\"serialization\"}}".to_vec());
    let capacity = cap.max(0) as usize;
    if bytes.len() > capacity {
        bytes = b"{\"error\":{\"kind\":\"response_too_large\"}}".to_vec();
    }
    if bytes.len() > capacity {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    }
    bytes.len() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("hello.txt"), "hello ferrumite").unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        fs::write(dir.path().join("nested/inside.txt"), "nested body").unwrap();
        dir
    }

    #[test]
    fn executes_all_fs_operations() {
        let dir = fixture();
        let write = execute(
            dir.path(),
            br#"{"operation":"write_text","path":"state/value.txt","content":"saved"}"#,
        )
        .unwrap();
        assert_eq!(write, serde_json::json!({ "ok": true }));
        let read = execute(
            dir.path(),
            br#"{"operation":"read_text","path":"state/value.txt"}"#,
        )
        .unwrap();
        assert_eq!(read, serde_json::json!({ "content": "saved" }));
        let bytes = execute(
            dir.path(),
            br#"{"operation":"write_bytes","path":"state/raw.bin","bytes":[0,1,255]}"#,
        )
        .unwrap();
        assert_eq!(bytes, serde_json::json!({ "ok": true }));
        assert_eq!(
            execute(
                dir.path(),
                br#"{"operation":"read_bytes","path":"state/raw.bin"}"#
            )
            .unwrap(),
            serde_json::json!({ "bytes": [0, 1, 255] })
        );
        assert!(
            execute(dir.path(), br#"{"operation":"list","path":"state"}"#).unwrap()["entries"]
                .is_array()
        );
        assert_eq!(
            execute(
                dir.path(),
                br#"{"operation":"stat","path":"state/value.txt"}"#
            )
            .unwrap()["stat"]["is_file"],
            true
        );
    }

    #[test]
    fn rejects_parent_absolute_and_symlink_escape() {
        let dir = fixture();
        assert!(matches!(
            read_text_file(dir.path(), "../secret"),
            Err(FsError::PathTraversal(_))
        ));
        assert!(matches!(
            read_text_file(dir.path(), "/etc/passwd"),
            Err(FsError::PathTraversal(_))
        ));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", dir.path().join("escape")).unwrap();
            assert!(matches!(
                read_text_file(dir.path(), "escape/passwd"),
                Err(FsError::PathTraversal(_))
            ));
            assert!(matches!(
                write_text_file(dir.path(), "escape/ferrumite-test", "denied"),
                Err(FsError::PathTraversal(_))
            ));
        }
    }

    #[test]
    fn bounds_file_reads() {
        let dir = fixture();
        fs::write(
            dir.path().join("large.bin"),
            vec![0; MAX_BINARY_READ_BYTES as usize + 1],
        )
        .unwrap();
        assert!(matches!(
            read_bytes(dir.path(), "large.bin"),
            Err(FsError::ResourceLimit(_))
        ));
    }

    #[test]
    fn rejects_invalid_requests() {
        let dir = fixture();
        assert!(matches!(
            execute(dir.path(), br#"{"operation":"write_text","path":"x"}"#),
            Err(FsError::InvalidRequest(_))
        ));
        assert!(matches!(
            execute(dir.path(), br#"{"operation":"remove","path":"x"}"#),
            Err(FsError::InvalidRequest(_))
        ));
    }
}

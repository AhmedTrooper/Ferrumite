//! Official persistent key-value plugin for Ferrumite.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum KvError {
    #[error("path traversal rejected: {0}")]
    PathTraversal(String),
    #[error("key is empty")]
    EmptyKey,
    #[error("io error: {0}")]
    Io(String),
    #[error("invalid store: {0}")]
    InvalidStore(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct KvStore {
    entries: std::collections::BTreeMap<String, serde_json::Value>,
}

pub fn get(base: &Path, store: &str, key: &str) -> Result<Option<serde_json::Value>, KvError> {
    validate_key(key)?;
    Ok(load(base, store)?.entries.get(key).cloned())
}

pub fn set(base: &Path, store: &str, key: &str, value: serde_json::Value) -> Result<(), KvError> {
    validate_key(key)?;
    let mut data = load(base, store)?;
    data.entries.insert(key.to_string(), value);
    save(base, store, &data)
}

pub fn delete(base: &Path, store: &str, key: &str) -> Result<bool, KvError> {
    validate_key(key)?;
    let mut data = load(base, store)?;
    let removed = data.entries.remove(key).is_some();
    save(base, store, &data)?;
    Ok(removed)
}

pub fn keys(base: &Path, store: &str) -> Result<Vec<String>, KvError> {
    Ok(load(base, store)?.entries.into_keys().collect())
}

fn load(base: &Path, store: &str) -> Result<KvStore, KvError> {
    let path = resolve_within(base, store)?;
    match std::fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|error| KvError::InvalidStore(error.to_string()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(KvStore::default()),
        Err(error) => Err(KvError::Io(error.to_string())),
    }
}

fn save(base: &Path, store: &str, data: &KvStore) -> Result<(), KvError> {
    let path = resolve_within(base, store)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| KvError::Io(error.to_string()))?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(
        &temporary,
        serde_json::to_vec(data).map_err(|error| KvError::InvalidStore(error.to_string()))?,
    )
    .map_err(|error| KvError::Io(error.to_string()))?;
    std::fs::rename(temporary, path).map_err(|error| KvError::Io(error.to_string()))
}

fn validate_key(key: &str) -> Result<(), KvError> {
    if key.is_empty() {
        Err(KvError::EmptyKey)
    } else {
        Ok(())
    }
}

fn resolve_within(base: &Path, relative: &str) -> Result<PathBuf, KvError> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(KvError::PathTraversal(relative.to_string()));
    }
    Ok(base.join(path))
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run(ptr: i32, len: i32, out_ptr: i32, out_cap: i32) -> i32 {
    let input = unsafe { std::slice::from_raw_parts(ptr as *const u8, len.max(0) as usize) };
    let request: serde_json::Value = match serde_json::from_slice(input) {
        Ok(request) => request,
        Err(error) => {
            return write_error(
                out_ptr,
                out_cap,
                &KvError::InvalidRequest(error.to_string()),
            );
        }
    };
    let base = std::env::var_os("FERRUM_APP_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let store = request
        .get("store")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("ferrumite-kv.json");
    let key = || {
        request
            .get("key")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| KvError::InvalidRequest("key is required".into()))
    };
    let result = match request.get("operation").and_then(serde_json::Value::as_str) {
        Some("get") => key().and_then(|key| {
            get(&base, store, key).map(|value| serde_json::json!({ "value": value }))
        }),
        Some("set") => key().and_then(|key| {
            let value = request
                .get("value")
                .cloned()
                .ok_or_else(|| KvError::InvalidRequest("value is required".into()))?;
            set(&base, store, key, value).map(|()| serde_json::json!({ "ok": true }))
        }),
        Some("delete") => key().and_then(|key| {
            delete(&base, store, key).map(|deleted| serde_json::json!({ "deleted": deleted }))
        }),
        Some("keys") => keys(&base, store).map(|keys| serde_json::json!({ "keys": keys })),
        Some(operation) => Err(KvError::InvalidRequest(format!(
            "unsupported operation: {operation}"
        ))),
        None => Err(KvError::InvalidRequest("operation is required".into())),
    };
    match result {
        Ok(value) => write_json(out_ptr, out_cap, &value),
        Err(error) => write_error(out_ptr, out_cap, &error),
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
fn write_error<T: Serialize>(ptr: i32, cap: i32, error: &T) -> i32 {
    write_json(ptr, cap, &serde_json::json!({ "error": error }))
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

    #[test]
    fn persists_values_and_keys() {
        let directory = tempfile::tempdir().unwrap();
        set(
            directory.path(),
            "state/store.json",
            "name",
            serde_json::json!("Ada"),
        )
        .unwrap();
        assert_eq!(
            get(directory.path(), "state/store.json", "name").unwrap(),
            Some(serde_json::json!("Ada"))
        );
        assert_eq!(
            keys(directory.path(), "state/store.json").unwrap(),
            ["name"]
        );
        assert!(delete(directory.path(), "state/store.json", "name").unwrap());
    }

    #[test]
    fn rejects_invalid_paths_and_keys() {
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            set(
                directory.path(),
                "../state.json",
                "x",
                serde_json::Value::Null
            ),
            Err(KvError::PathTraversal(_))
        ));
        assert!(matches!(
            set(directory.path(), "state.json", "", serde_json::Value::Null),
            Err(KvError::EmptyKey)
        ));
    }

    #[test]
    fn serializes_error_envelopes_with_kind_and_message() {
        assert_eq!(
            serde_json::to_value(KvError::Io("disk full".to_string())).unwrap(),
            serde_json::json!({ "kind": "io", "message": "disk full" })
        );
        assert_eq!(
            serde_json::to_value(KvError::PathTraversal("../x".to_string())).unwrap(),
            serde_json::json!({ "kind": "path_traversal", "message": "../x" })
        );
        assert_eq!(
            serde_json::to_value(KvError::EmptyKey).unwrap(),
            serde_json::json!({ "kind": "empty_key" })
        );
    }

    #[test]
    fn declares_the_standard_run_guest_abi() {
        let source = include_str!("lib.rs");
        assert!(source.contains(
            "pub extern \"C\" fn run(ptr: i32, len: i32, out_ptr: i32, out_cap: i32) -> i32"
        ));
        assert!(source.contains("pub extern \"C\" fn ferrum_alloc(len: i32) -> i32"));
        assert!(source.contains("pub extern \"C\" fn ferrum_dealloc(ptr: i32, len: i32)"));
    }
}

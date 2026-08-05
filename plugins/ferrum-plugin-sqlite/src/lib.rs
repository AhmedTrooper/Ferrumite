//! Official SQLite plugin for Ferrumite.

use std::path::{Component, Path, PathBuf};

use rusqlite::{
    Connection,
    hooks::{AuthAction, AuthContext, Authorization},
    types::ValueRef,
};
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum SqliteError {
    #[error("path traversal rejected: {0}")]
    PathTraversal(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("sqlite error: {0}")]
    Sqlite(String),
    #[error("io error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub changes: usize,
}

pub fn execute(base: &Path, database: &str, sql: &str) -> Result<usize, SqliteError> {
    let connection = open(base, database)?;
    connection.execute_batch(sql).map_err(sqlite_error)?;
    Ok(connection.changes() as usize)
}

pub fn query(base: &Path, database: &str, sql: &str) -> Result<QueryResult, SqliteError> {
    let connection = open(base, database)?;
    let mut statement = connection.prepare(sql).map_err(sqlite_error)?;
    let columns = statement
        .column_names()
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let mut rows = Vec::new();
    let mut result = statement.query([]).map_err(sqlite_error)?;
    while let Some(row) = result.next().map_err(sqlite_error)? {
        let mut values = Vec::with_capacity(row.as_ref().column_count());
        for index in 0..row.as_ref().column_count() {
            values.push(value_to_json(row.get_ref(index).map_err(sqlite_error)?));
        }
        rows.push(values);
    }
    Ok(QueryResult {
        columns,
        rows,
        changes: 0,
    })
}

fn open(base: &Path, database: &str) -> Result<Connection, SqliteError> {
    let path = resolve_within(base, database)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| SqliteError::Io(error.to_string()))?;
    }
    let connection = Connection::open(path).map_err(sqlite_error)?;
    connection.authorizer(Some(|context: AuthContext<'_>| match context.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } => Authorization::Deny,
        _ => Authorization::Allow,
    }));
    Ok(connection)
}

fn resolve_within(base: &Path, relative: &str) -> Result<PathBuf, SqliteError> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(SqliteError::PathTraversal(relative.to_string()));
    }
    Ok(base.join(path))
}

fn value_to_json(value: ValueRef<'_>) -> serde_json::Value {
    match value {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(value) => serde_json::json!(value),
        ValueRef::Real(value) => serde_json::json!(value),
        ValueRef::Text(value) => {
            serde_json::Value::String(String::from_utf8_lossy(value).into_owned())
        }
        ValueRef::Blob(value) => {
            serde_json::Value::Array(value.iter().map(|byte| serde_json::json!(byte)).collect())
        }
    }
}

fn sqlite_error(error: rusqlite::Error) -> SqliteError {
    SqliteError::Sqlite(error.to_string())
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
                &SqliteError::InvalidRequest(error.to_string()),
            );
        }
    };
    let base = std::env::var_os("FERRUM_APP_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let database = request
        .get("database")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("ferrumite.db");
    let result = match request.get("operation").and_then(serde_json::Value::as_str) {
        Some("execute") => request
            .get("sql")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SqliteError::InvalidRequest("sql is required".into()))
            .and_then(|sql| {
                execute(&base, database, sql).map(|changes| serde_json::json!({"changes": changes}))
            }),
        Some("query") => request
            .get("sql")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SqliteError::InvalidRequest("sql is required".into()))
            .and_then(|sql| {
                query(&base, database, sql)
                    .map(|result| serde_json::to_value(result).unwrap_or_default())
            }),
        Some(operation) => Err(SqliteError::InvalidRequest(format!(
            "unsupported operation: {operation}"
        ))),
        None => Err(SqliteError::InvalidRequest("operation is required".into())),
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
    write_json(ptr, cap, &serde_json::json!({"error": error}))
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
    fn executes_and_queries_with_json_values() {
        let directory = tempfile::tempdir().unwrap();
        execute(
            directory.path(),
            "data/app.db",
            "CREATE TABLE users (id INTEGER, name TEXT); INSERT INTO users VALUES (1, 'Ada');",
        )
        .unwrap();
        let result = query(
            directory.path(),
            "data/app.db",
            "SELECT id, name FROM users",
        )
        .unwrap();
        assert_eq!(result.columns, ["id", "name"]);
        assert_eq!(
            result.rows,
            vec![vec![serde_json::json!(1), serde_json::json!("Ada")]]
        );
    }

    #[test]
    fn rejects_database_escape() {
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            execute(directory.path(), "../outside.db", "SELECT 1"),
            Err(SqliteError::PathTraversal(_))
        ));
    }

    #[test]
    fn rejects_attached_database_escape() {
        let directory = tempfile::tempdir().unwrap();
        let error = execute(
            directory.path(),
            "app.db",
            "ATTACH DATABASE '../outside.db' AS outside",
        )
        .unwrap_err();
        assert!(matches!(error, SqliteError::Sqlite(_)));
        assert!(
            !directory
                .path()
                .parent()
                .unwrap()
                .join("outside.db")
                .exists()
        );
    }

    #[test]
    fn serializes_error_envelopes_with_kind_and_message() {
        assert_eq!(
            serde_json::to_value(SqliteError::Io("locked".to_string())).unwrap(),
            serde_json::json!({ "kind": "io", "message": "locked" })
        );
        assert_eq!(
            serde_json::to_value(SqliteError::InvalidRequest("sql is required".to_string()))
                .unwrap(),
            serde_json::json!({ "kind": "invalid_request", "message": "sql is required" })
        );
        assert_eq!(
            serde_json::to_value(SqliteError::PathTraversal("../x".to_string())).unwrap(),
            serde_json::json!({ "kind": "path_traversal", "message": "../x" })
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

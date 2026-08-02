//! `fs:*` invoke command handlers.

use super::*;
use crate::fs_watcher;

/// Register `fs:watch` and `fs:unwatch` invoke commands on the
/// router. Handlers are synchronous because `notify::recommended_watcher`
/// only needs to construct the watcher object; the actual event
/// delivery happens on notify's own background thread.
///
/// Both handlers validate inputs and surface errors as `{ "err": "..." }`
/// JSON values (matching the rest of the `register_*` handlers in this
/// module) — capability gating is enforced at the [`ferrum_api`] layer
/// via the `gated_invoke_handler` builder, since permission identifiers
/// live in app config and we want the same deny-overrides-allow path
/// as `fs:write` (P-05).
pub fn register_fs_commands(
    router: &Arc<FerrumIpcRouter>,
    fs_watchers: &Arc<fs_watcher::FsWatcherRegistry>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    let r = Arc::clone(router);
    let w = Arc::clone(fs_watchers);
    let e = Arc::clone(enforcer);
    router.register_command("fs:watch".to_string(), move |args: serde_json::Value| {
        let path_str = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing string field 'path'" }))?;
        if !e.verify_path_permission("fs:watch", path_str)
            && !e.verify_path_permission("fs:read", path_str)
        {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path_str) }),
            );
        }
        let recursive = args
            .get("recursive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let path = std::path::PathBuf::from(path_str);
        match w.watch(&r, path, recursive) {
            Ok(id) => Ok(serde_json::json!({ "ok": { "id": id } })),
            Err(e) => Err(serde_json::json!({ "err": e })),
        }
    });

    let w = Arc::clone(fs_watchers);
    router.register_command("fs:unwatch".to_string(), move |args: serde_json::Value| {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing string field 'id'" }))?;
        match w.unwatch(id) {
            Ok(()) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:read-text".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::read_to_string(&expanded) {
            Ok(body) => Ok(serde_json::json!({ "ok": true, "body": body })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:read-bytes".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::read(&expanded) {
            Ok(bytes) => {
                use base64::prelude::*;
                Ok(serde_json::json!({ "ok": true, "bytes": BASE64_STANDARD.encode(&bytes) }))
            }
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:write-text".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing content" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        if let Some(parent) = std::path::Path::new(&expanded).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&expanded, content.as_bytes()) {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:write-bytes".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        let bytes_b64 = args
            .get("bytes")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing bytes" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        use base64::prelude::*;
        let bytes = BASE64_STANDARD
            .decode(bytes_b64)
            .map_err(|e| serde_json::json!({ "err": format!("invalid base64: {}", e) }))?;
        let expanded = crate::host::enforcer::expand_variables(path);
        if let Some(parent) = std::path::Path::new(&expanded).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&expanded, bytes) {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:list-dir".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::read_dir(&expanded) {
            Ok(rd) => {
                let mut out = Vec::new();
                for ent in rd.filter_map(|e| e.ok()) {
                    let meta = ent.metadata().ok();
                    out.push(serde_json::json!({
                        "name": ent.file_name().to_string_lossy().into_owned(),
                        "path": ent.path().to_string_lossy().into_owned(),
                        "is_dir": meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                        "is_file": meta.as_ref().map(|m| m.is_file()).unwrap_or(false),
                        "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    }));
                }
                out.sort_by(|a, b| a["name"].as_str().unwrap().cmp(b["name"].as_str().unwrap()));
                Ok(serde_json::json!({ "ok": true, "entries": out }))
            }
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:stat".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::metadata(&expanded) {
            Ok(meta) => Ok(serde_json::json!({
                "ok": true,
                "stat": {
                    "path": path,
                    "is_dir": meta.is_dir(),
                    "is_file": meta.is_file(),
                    "size": meta.len(),
                }
            })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:mkdir".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::create_dir_all(&expanded) {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:remove".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        let path_obj = std::path::Path::new(&expanded);
        let res = if path_obj.is_dir() {
            std::fs::remove_dir_all(path_obj)
        } else {
            std::fs::remove_file(path_obj)
        };
        match res {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:exists".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        Ok(serde_json::json!({ "ok": true, "exists": std::path::Path::new(&expanded).exists() }))
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:rename".to_string(), move |args| {
        let from = args
            .get("from")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing from" }))?;
        let to = args
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing to" }))?;
        if !e.verify_path_permission("fs:write", from) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", from) }),
            );
        }
        if !e.verify_path_permission("fs:write", to) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", to) }),
            );
        }
        let expanded_from = crate::host::enforcer::expand_variables(from);
        let expanded_to = crate::host::enforcer::expand_variables(to);
        if let Some(parent) = std::path::Path::new(&expanded_to).parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
        }
        std::fs::rename(&expanded_from, &expanded_to)
            .map(|_| serde_json::json!({ "ok": true }))
            .map_err(|e| serde_json::json!({ "err": e.to_string() }))
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:copy".to_string(), move |args| {
        let from = args
            .get("from")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing from" }))?;
        let to = args
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing to" }))?;
        if !e.verify_path_permission("fs:read", from) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", from) }),
            );
        }
        if !e.verify_path_permission("fs:write", to) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", to) }),
            );
        }
        let expanded_from = crate::host::enforcer::expand_variables(from);
        let expanded_to = crate::host::enforcer::expand_variables(to);
        let source = std::path::Path::new(&expanded_from);
        if source.is_dir() {
            return Err(serde_json::json!({ "err": "fs:copy only supports files" }));
        }
        if let Some(parent) = std::path::Path::new(&expanded_to).parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
        }
        std::fs::copy(source, &expanded_to)
            .map(|bytes| serde_json::json!({ "ok": true, "bytes": bytes }))
            .map_err(|e| serde_json::json!({ "err": e.to_string() }))
    });
}

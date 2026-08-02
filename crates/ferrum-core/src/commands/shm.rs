//! `shm:*` invoke command handlers.

use super::*;

/// Register all `shm:*` invoke commands. Each handler is synchronous —
/// `ShmRegistry` is `Send + Sync` and backed by `DashMap`, so there's no
/// need for an async hop. We do still need a short-lived current-thread
/// tokio runtime to satisfy the router's async `register_command` API,
/// matching the `register_os_commands` / `register_proxy_commands`
/// pattern.
pub fn register_shm_commands(
    router: &Arc<FerrumIpcRouter>,
    shm: &Arc<ferrum_shm_bridge::ShmRegistry>,
) {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use ferrum_ipc_protocol::messages::{
        ShmAllocRequest, ShmAttachRequest, ShmFreeRequest, ShmReadRequest, ShmWriteRequest,
    };

    fn err(e: impl std::fmt::Display) -> serde_json::Value {
        serde_json::json!({ "err": format!("{e}") })
    }

    let shm_for_handlers = Arc::clone(shm);

    // ── shm:alloc ──
    let alloc_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmAllocRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let h = s.alloc(req.byte_len).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "id": h.id,
                "byte_len": h.byte_len,
                "owner_pid": h.owner_pid,
            }))
        }
    };

    // ── shm:attach ──
    let attach_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmAttachRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let h = s.attach(&req.id).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "id": h.id,
                "byte_len": h.byte_len,
                "owner_pid": h.owner_pid,
            }))
        }
    };

    // ── shm:write ──
    let write_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmWriteRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let bytes = BASE64
                .decode(req.data_b64.as_bytes())
                .map_err(|e| err(format!("base64 decode: {e}")))?;
            s.write(&req.id, req.offset, &bytes).map_err(err)?;
            Ok(serde_json::json!({ "ok": true, "wrote": bytes.len() }))
        }
    };

    // ── shm:read ──
    let read_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmReadRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let bytes = s.read(&req.id, req.offset, req.len).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "data_b64": BASE64.encode(&bytes),
            }))
        }
    };

    // ── shm:free ──
    let free_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmFreeRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            s.free(&req.id).map_err(err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    // ── shm:share (re-share an existing handle without re-allocating) ──
    let share_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            // The wire payload reuses `ShmAttachRequest` because both
            // share the same single `id` field.
            let req: ShmAttachRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let meta = s.share(&req.id).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "id": meta.id,
                "byte_len": meta.byte_len,
                "owner_pid": meta.owner_pid,
                "version": meta.version,
            }))
        }
    };

    let router_for_register = Arc::clone(router);

    router_for_register.register_command("shm:alloc".into(), alloc_handler);
    router_for_register.register_command("shm:attach".into(), attach_handler);
    router_for_register.register_command("shm:write".into(), write_handler);
    router_for_register.register_command("shm:read".into(), read_handler);
    router_for_register.register_command("shm:free".into(), free_handler);
    router_for_register.register_command("shm:share".into(), share_handler);
}

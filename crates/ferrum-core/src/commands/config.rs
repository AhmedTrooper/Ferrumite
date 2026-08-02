//! `config:*` and `secret:*` invoke command handlers.

use super::*;

/// Register `config:get`, `config:set`, `config:remove`, `config:reset`,
/// `secret:get`, `secret:set`, and `secret:delete` invoke commands on the
/// router. Each one translates a wire-format payload into the equivalent
/// [`ferrum_config`] call and returns the result as JSON.
///
/// We intentionally keep the handler synchronous: the registry operations
/// are all in-memory + small fsyncs, so we don't need an async runtime
/// per command.
pub fn register_config_commands(
    router: &Arc<FerrumIpcRouter>,
    config_store: &Arc<ferrum_config::ConfigStore>,
    secret_store: &Arc<ferrum_config::SecretStore>,
) {
    use ferrum_config::Scope;
    use ferrum_ipc_protocol::messages::{
        ConfigOp, ConfigPayload, ConfigScope as WireScope, SecretOp, SecretPayload,
    };

    fn wire_to_scope(w: WireScope) -> Scope {
        match w {
            WireScope::Window { label } => Scope::Window { label },
            WireScope::App => Scope::App,
            WireScope::Global => Scope::Global,
            WireScope::WindowState => Scope::WindowState,
        }
    }

    let config_store_a = Arc::clone(config_store);
    let config_handler =
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let payload: ConfigPayload = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let scope = wire_to_scope(payload.scope);
            match payload.op {
                ConfigOp::Get => {
                    let path = payload
                        .path
                        .as_deref()
                        .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
                    match config_store_a.get(&scope, path) {
                        Some(v) => Ok(serde_json::json!({ "ok": true, "value": v })),
                        None => Err(serde_json::json!({
                            "err": format!("not found: {path}")
                        })),
                    }
                }
                ConfigOp::Set => {
                    let path = payload
                        .path
                        .clone()
                        .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
                    let value = payload
                        .value
                        .clone()
                        .ok_or_else(|| serde_json::json!({ "err": "missing value" }))?;
                    config_store_a
                        .set(scope, path, value)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
                ConfigOp::Remove => {
                    let path = payload
                        .path
                        .as_deref()
                        .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
                    config_store_a
                        .remove(scope, path)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
                ConfigOp::Reset => {
                    config_store_a
                        .reset(scope)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
            }
        };

    let secret_store_a = Arc::clone(secret_store);
    let secret_handler =
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let payload: SecretPayload = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            match payload.op {
                SecretOp::Get => match secret_store_a.get(&payload.key) {
                    Ok(s) => Ok(serde_json::json!({ "ok": true, "value": s })),
                    Err(ferrum_config::SecretError::NotFound(_)) => {
                        Err(serde_json::json!({ "err": "not found" }))
                    }
                    Err(e) => Err(serde_json::json!({ "err": format!("{e}") })),
                },
                SecretOp::Set => {
                    let v = payload
                        .value
                        .as_deref()
                        .ok_or_else(|| serde_json::json!({ "err": "missing value" }))?;
                    secret_store_a
                        .set(&payload.key, v)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
                SecretOp::Delete => match secret_store_a.delete(&payload.key) {
                    Ok(()) => Ok(serde_json::json!({ "ok": true })),
                    Err(ferrum_config::SecretError::NotFound(_)) => {
                        Err(serde_json::json!({ "err": "not found" }))
                    }
                    Err(e) => Err(serde_json::json!({ "err": format!("{e}") })),
                },
            }
        };

    let router_for_register = Arc::clone(router);

    router_for_register.register_command("config:exec".to_string(), config_handler);
    router_for_register.register_command("secret:exec".to_string(), secret_handler);
}

/// Subscribe to the [`ConfigStore`]'s change list and forward every event
/// as a `MessageType::ConfigChanged` packet to the App process. The App
/// translates the packet into a `ferrum-config-changed` CustomEvent on
/// every WebView.
pub fn install_config_change_forwarder(
    router: &Arc<FerrumIpcRouter>,
    config_store: &Arc<ferrum_config::ConfigStore>,
) {
    use ferrum_config::{ConfigChange, ConfigChangeOrigin, Scope};
    use ferrum_ipc_protocol::messages::{
        ConfigChangeWireOrigin, ConfigChangedPayload, ConfigScope as WireScope, MessageHeader,
        MessageType,
    };

    fn wire_scope(s: &Scope) -> WireScope {
        match s {
            Scope::Window { label } => WireScope::Window {
                label: label.clone(),
            },
            Scope::App => WireScope::App,
            Scope::Global => WireScope::Global,
            Scope::WindowState => WireScope::WindowState,
        }
    }

    let router = Arc::clone(router);
    config_store.on_change(move |change: ConfigChange| {
        let origin = match change.origin {
            ConfigChangeOrigin::Memory => ConfigChangeWireOrigin::Memory,
            ConfigChangeOrigin::Disk => ConfigChangeWireOrigin::Disk,
        };
        let payload = ConfigChangedPayload {
            scope: wire_scope(&change.scope),
            path: change.path,
            value: change.value,
            origin,
        };
        let body = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(_) => return,
        };
        let header = MessageHeader::new(MessageType::ConfigChanged, 0, 0, 0, body.len() as u32);
        let router = Arc::clone(&router);
        tokio::spawn(async move {
            use crate::ipc::ProcessIdentity;
            let _ = router
                .dispatch_packet(ProcessIdentity::App, &header, &body)
                .await;
        });
    });
}

//! `proxy:config` invoke command handler.

use super::*;

/// Register `proxy:config` invoke command on the router. JS code calls
/// this through the standard `invoke('proxy:config', { ... })` pipeline.
///
/// The wire-format payload is [`ferrum_ipc_protocol::ProxyConfigPayload`]
/// — we translate it to [`ferrum_net::ProxyConfig`] / [`ProxyScope`] / etc.
/// at the boundary so the IPC protocol crate stays free of ferrum-net.
pub fn register_proxy_commands(
    router: &Arc<FerrumIpcRouter>,
    registry: &Arc<ferrum_net::ProxyRegistry>,
) {
    use ferrum_ipc_protocol::messages::{
        ProxyConfigPayload, ProxyScope as WireScope, ProxySourceKind as WireKind,
    };
    use ferrum_net::{ProxyScope, ProxySourceKind};

    // Reusable closure that performs the actual config install. Kept
    // outside the handler so the handler closure itself doesn't have to
    // capture the `!Send` `ProxyRegistry` (which transitively holds a
    // `boa_engine::Context`).
    fn install_from_payload(
        registry: &Arc<ferrum_net::ProxyRegistry>,
        payload: ProxyConfigPayload,
    ) -> Result<serde_json::Value, serde_json::Value> {
        let scope = match payload.scope {
            WireScope::Call => ProxyScope::Call,
            WireScope::Window => ProxyScope::Window,
            WireScope::App => ProxyScope::App,
            WireScope::Global => ProxyScope::Global,
        };
        let kind = match payload.kind {
            WireKind::Off => ProxySourceKind::Off,
            WireKind::Manual => ProxySourceKind::Manual,
            WireKind::System => ProxySourceKind::System,
            WireKind::Wpad => ProxySourceKind::Wpad,
            WireKind::Pac => ProxySourceKind::Pac,
            WireKind::Inherited => ProxySourceKind::Inherited,
        };
        let empty = payload.http.is_none()
            && payload.https.is_none()
            && payload.fallback.is_none()
            && payload.pac.is_none();
        if empty && matches!(kind, ProxySourceKind::Off) {
            registry.install(scope, None);
            return Ok(serde_json::json!({
                "ok": true,
                "scope": payload.scope,
                "cleared": true
            }));
        }
        let cfg = ferrum_net::ProxyRegistry::build_config(
            scope,
            payload.scope_id.clone(),
            kind,
            payload.http.clone(),
            payload.https.clone(),
            payload.fallback.clone(),
            payload.no_proxy.clone(),
        )
        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
        if let Some(pac_src) = payload.pac.as_deref() {
            registry.install_pac_source(Some(pac_src.to_string()));
        }
        registry.install(scope, Some(cfg));
        Ok(serde_json::json!({ "ok": true, "scope": payload.scope }))
    }

    let registry_arc = Arc::clone(registry);
    let handler = move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
        let payload: ProxyConfigPayload = serde_json::from_value(args)
            .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
        install_from_payload(&registry_arc, payload)
    };

    // The router's register_command is async. We register synchronously by
    // spinning up a short-lived runtime — `register_proxy_commands` is
    // always called during bootstrap, before any other runtime is up.
    let router_for_register = Arc::clone(router);

    router_for_register.register_command("proxy:config".to_string(), handler)
}

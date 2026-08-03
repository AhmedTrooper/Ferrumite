//! `window:*` invoke command handlers.

use super::*;

pub fn register_window_commands(router: &Arc<FerrumIpcRouter>) {
    let r_create = Arc::clone(router);
    router.register_command(
        "window:create".to_string(),
        move |args: serde_json::Value| {
            let config: ferrum_ipc_protocol::messages::WindowConfig = serde_json::from_value(
                args.clone(),
            )
            .map_err(|e| serde_json::json!({ "err": format!("bad window config: {}", e) }))?;
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let payload = ferrum_ipc_protocol::messages::WindowCreatePayload {
                config,
                url,
                runtime: true,
            };
            let payload_bytes = serde_json::to_vec(&payload)
                .map_err(|e| serde_json::json!({ "err": format!("Serialization error: {}", e) }))?;
            let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                ferrum_ipc_protocol::messages::MessageType::WindowCreate,
                0,
                0,
                0,
                payload_bytes.len() as u32,
            );

            let r2 = Arc::clone(&r_create);
            tokio::spawn(async move {
                let _ = r2
                    .dispatch_packet(crate::ipc::ProcessIdentity::App, &header, &payload_bytes)
                    .await;
            });

            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

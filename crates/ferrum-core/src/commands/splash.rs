//! `splashscreen:close` invoke command handler (P-16).

use super::*;

/// Register the `splashscreen:close` invoke command (P-16).
///
/// JS apps with a splash window call
/// `window.ferrum.splashscreen.close()` (or `.close('custom-label')`)
/// once the main window's first frame has fired. The handler builds
/// a `WindowCommand` with `command = "destroy"` and dispatches it to
/// the App process's window registry, where it tears down the native
/// window and frees the WebRender memory immediately. The optional
/// `label` arg defaults to `"splash"` (the canonical label documented
/// in `docs/splash_screen_integration.md`).
pub fn register_splashscreen_commands(router: &Arc<FerrumIpcRouter>) {
    let r_close = Arc::clone(router);
    router.register_command(
        "splashscreen:close".to_string(),
        move |args: serde_json::Value| {
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("splash")
                .to_string();
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: label,
                command: "destroy".to_string(),
                args: serde_json::json!({}),
            };
            let payload_bytes = serde_json::to_vec(&payload)
                .map_err(|e| serde_json::json!({ "err": format!("Serialization error: {}", e) }))?;
            let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                ferrum_ipc_protocol::messages::MessageType::WindowCommand,
                0,
                0,
                0,
                payload_bytes.len() as u32,
            );

            let r2 = Arc::clone(&r_close);
            tokio::spawn(async move {
                let _ = r2
                    .dispatch_packet(crate::ipc::ProcessIdentity::App, &header, &payload_bytes)
                    .await;
            });

            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

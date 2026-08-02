//! `menu:set` invoke command bridge (P-23).

use super::*;

/// Register the bridge invoke command for the application menu
/// (P-23). The actual application menu lives in the App process; we
/// bridge by sending `WindowCommand` packets.
pub fn register_menu_bridge_commands(router: &Arc<FerrumIpcRouter>) {
    let r_set = Arc::clone(router);
    router.register_command("menu:set".to_string(), move |args: serde_json::Value| {
        let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
            window_label: "*".to_string(),
            command: "menu:set".to_string(),
            args,
        };
        let payload_bytes = serde_json::to_vec(&payload)
            .map_err(|e| serde_json::json!({ "err": format!("serialisation: {e}") }))?;
        let header = ferrum_ipc_protocol::messages::MessageHeader::new(
            ferrum_ipc_protocol::messages::MessageType::WindowCommand,
            0,
            0,
            0,
            payload_bytes.len() as u32,
        );
        let r_clone = Arc::clone(&r_set);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let result = rt.block_on(async move {
                use crate::ipc::ProcessIdentity;
                r_clone
                    .dispatch_packet(ProcessIdentity::App, &header, &payload_bytes)
                    .await
            });
            let _ = tx.send(result);
        });
        rx.recv()
            .map_err(|_| serde_json::json!({ "err": "menu:set thread died" }))?
            .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
        Ok(serde_json::json!({ "ok": true }))
    });
}

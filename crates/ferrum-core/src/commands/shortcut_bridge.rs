//! `shortcut:*` bridge commands.

use super::*;

pub fn register_shortcut_bridge_commands(
    router: &Arc<FerrumIpcRouter>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    let r_set = Arc::clone(router);
    let e = Arc::clone(enforcer);
    router.register_command(
        "shortcut:registerGlobal".to_string(),
        move |args: serde_json::Value| {
            if !e.verify_generic_permission("shortcut:global") {
                return Err(serde_json::json!({ "err": "Permission denied: shortcut:global" }));
            }
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "shortcut:register-global".to_string(),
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
                .map_err(|_| serde_json::json!({ "err": "register-global thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );

    let r_unset = Arc::clone(router);
    router.register_command(
        "shortcut:unregisterGlobal".to_string(),
        move |args: serde_json::Value| {
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "shortcut:unregister-global".to_string(),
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
            let r_clone = Arc::clone(&r_unset);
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
                .map_err(|_| serde_json::json!({ "err": "unregister-global thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

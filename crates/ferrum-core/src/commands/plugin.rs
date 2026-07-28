//! `plugin:*` invoke command handlers.

use super::*;

pub fn register_plugin_commands(
    router: &Arc<FerrumIpcRouter>,
    plugin_workers: Arc<parking_lot::Mutex<std::collections::HashMap<String, u32>>>,
) {
    let workers = Arc::clone(&plugin_workers);
    router.register_command("plugin:list".to_string(), move |_args| {
        let guard = workers.lock();
        let list: Vec<serde_json::Value> = guard
            .iter()
            .map(|(id, pid)| {
                serde_json::json!({
                    "id": id,
                    "pid": pid,
                })
            })
            .collect();
        Ok(serde_json::json!(list))
    });

    let r_kill = Arc::clone(router);
    router.register_command("plugin:kill".to_string(), move |args| {
        let plugin_id = args
            .get("plugin_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "plugin:kill requires { plugin_id }" }))?;

        let kill_payload = ferrum_ipc_protocol::messages::PluginKillPayload {
            plugin_id: plugin_id.to_string(),
        };
        let payload_bytes = serde_json::to_vec(&kill_payload).map_err(
            |e| serde_json::json!({ "err": format!("failed to serialize PluginKillPayload: {e}") }),
        )?;
        let header = ferrum_ipc_protocol::messages::MessageHeader::new(
            ferrum_ipc_protocol::messages::MessageType::PluginKill,
            0,
            0,
            0,
            payload_bytes.len() as u32,
        );

        let r_disp = Arc::clone(&r_kill);
        tokio::spawn(async move {
            let _ = r_disp
                .dispatch_packet(
                    crate::ipc::ProcessIdentity::PluginBroker,
                    &header,
                    &payload_bytes,
                )
                .await;
        });

        Ok(serde_json::json!({ "ok": true, "plugin_id": plugin_id }))
    });
}
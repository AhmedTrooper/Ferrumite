//! `plugin:*` invoke command handlers.

use super::*;

const MAX_PLUGIN_FILE_IMPORT_BYTES: u64 = 48 * 1024;

fn import_file_into_plugin(
    plugin_id: &str,
    destination: &str,
    source: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let relative = std::path::Path::new(destination);
    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir | std::path::Component::Prefix(_)
            )
        })
        || relative.as_os_str().is_empty()
    {
        return Err("destination must be a non-empty relative path".into());
    }
    let metadata = std::fs::metadata(source).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("selected path is not a regular file".into());
    }
    if metadata.len() > MAX_PLUGIN_FILE_IMPORT_BYTES {
        return Err(format!(
            "selected file is {} bytes; import limit is {} bytes",
            metadata.len(),
            MAX_PLUGIN_FILE_IMPORT_BYTES
        ));
    }

    let root = crate::plugin_worker::plugin_data_dir(plugin_id);
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let canonical_root = std::fs::canonicalize(&root).map_err(|error| error.to_string())?;
    let relative_parent = relative
        .parent()
        .unwrap_or_else(|| std::path::Path::new(""));
    let mut parent = canonical_root.clone();
    for component in relative_parent.components() {
        parent.push(component.as_os_str());
        match std::fs::create_dir(&parent) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
        parent = std::fs::canonicalize(&parent).map_err(|error| error.to_string())?;
        if !parent.starts_with(&canonical_root) {
            return Err("destination escapes the plugin data directory".into());
        }
    }
    let file_name = relative
        .file_name()
        .ok_or_else(|| "destination must name a file".to_string())?;
    let target = parent.join(file_name);
    if target.exists() {
        let canonical_target = std::fs::canonicalize(&target).map_err(|error| error.to_string())?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err("destination escapes the plugin data directory".into());
        }
    }
    let bytes = std::fs::read(source).map_err(|error| error.to_string())?;
    std::fs::write(&target, bytes).map_err(|error| error.to_string())?;
    Ok(target)
}

pub fn register_plugin_commands(
    router: &Arc<FerrumIpcRouter>,
    plugin_workers: Arc<parking_lot::Mutex<std::collections::HashMap<String, u32>>>,
    dialogs: Arc<ferrum_os::dialogs::DialogService>,
    config: Arc<crate::host::config::FerrumConfig>,
    enforcer: Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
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

    let dialogs = Arc::clone(&dialogs);
    let config = Arc::clone(&config);
    let enforcer = Arc::clone(&enforcer);
    router.register_command("plugin:import-file".to_string(), move |args| {
        if !enforcer.verify_generic_permission("plugin:import-file") {
            return Err(serde_json::json!({ "err": "Permission denied: plugin:import-file" }));
        }
        let plugin_id = args
            .get("plugin_id")
            .and_then(|value| value.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "plugin:import-file requires plugin_id" }))?;
        let destination = args
            .get("destination")
            .and_then(|value| value.as_str())
            .ok_or_else(
                || serde_json::json!({ "err": "plugin:import-file requires destination" }),
            )?;
        if !config
            .plugins
            .instances
            .iter()
            .any(|instance| instance.id == plugin_id)
        {
            return Err(serde_json::json!({ "err": "unknown plugin_id" }));
        }
        let source = dialogs
            .open_file(ferrum_os::OpenFileOpts::default())
            .map_err(|error| serde_json::json!({ "err": error.to_string() }))?;
        let Some(source) = source else {
            return Ok(serde_json::json!({ "ok": true, "path": null }));
        };
        import_file_into_plugin(plugin_id, destination, &source)
            .map_err(|error| serde_json::json!({ "err": error }))?;
        Ok(serde_json::json!({ "ok": true, "path": destination }))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_rejects_unsafe_destinations_before_io() {
        let source = std::path::Path::new("does-not-need-to-exist");
        for destination in ["", "../escape.txt", "/absolute.txt"] {
            let error = import_file_into_plugin("test-plugin", destination, source).unwrap_err();
            assert!(error.contains("relative path"), "{destination}: {error}");
        }
    }

    #[test]
    fn import_rejects_oversized_source() {
        let dir =
            std::env::temp_dir().join(format!("ferrum-plugin-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("large.bin");
        std::fs::write(&source, vec![0; MAX_PLUGIN_FILE_IMPORT_BYTES as usize + 1]).unwrap();
        let error = import_file_into_plugin("test-plugin", "large.bin", &source).unwrap_err();
        assert!(error.contains("import limit"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

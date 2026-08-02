//! Application lifecycle invoke command handlers.

use super::*;

/// Register the `app:mark-boot-good` invoke command (P-20).
///
/// JS apps call `window.ferrum.invoke('app:mark-boot-good')` once
/// their first frame has rendered stably to tell the rollback
/// registry "this build is healthy, don't auto-revert me". Idempotent
/// — calling it twice is safe and only updates the registry file
/// once. The Rust-side equivalent is `FerrumEngineCore::mark_boot_good`,
/// which the App process calls from its `DelegateAction::RevealWindow`
/// path as a fallback.
pub fn register_app_lifecycle_commands(
    router: &Arc<FerrumIpcRouter>,
    rollback_slot: Arc<parking_lot::Mutex<Option<Arc<ferrum_updater::RollbackRegistry>>>>,
    shutdown_notifier: Arc<tokio::sync::Notify>,
    config: Arc<crate::host::config::FerrumConfig>,
) {
    router.register_command(
        "app:mark-boot-good".to_string(),
        move |_args: serde_json::Value| {
            if let Some(reg) = rollback_slot.lock().clone() {
                reg.mark_good();
                Ok(serde_json::json!({ "ok": true, "marked": true }))
            } else {
                Ok(serde_json::json!({
                    "ok": false,
                    "err": "rollback registry not installed (no updater config)"
                }))
            }
        },
    );

    router.register_command("app:quit".to_string(), move |_args| {
        shutdown_notifier.notify_one();
        Ok(serde_json::json!({ "ok": true }))
    });

    router.register_command("app:metadata".to_string(), move |_args| {
        let identifier = config
            .bundle_id
            .clone()
            .or_else(|| {
                config
                    .deep_links
                    .as_ref()
                    .and_then(|links| links.bundle_id.clone())
            })
            .unwrap_or_else(|| crate::host::config::derive_bundle_id(&config.app.name));
        Ok(serde_json::json!({
            "name": config.app.name,
            "version": config.app.version,
            "identifier": identifier
        }))
    });

    router.register_command("app:path".to_string(), move |args| {
        let name = args
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| serde_json::json!({ "err": "app:path requires a string name" }))?;
        let path = match name {
            "appData" => crate::window_state::app_data_dir(),
            "temp" => std::env::temp_dir(),
            "executable" => std::env::current_exe().map_err(|error| {
                serde_json::json!({ "err": format!("failed to resolve executable path: {error}") })
            })?,
            _ => {
                return Err(serde_json::json!({
                    "err": format!("unsupported application path: {name}")
                }));
            }
        };
        Ok(serde_json::json!({ "path": path }))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn quit_notifies_the_main_shutdown_path() {
        let router = Arc::new(FerrumIpcRouter::new());
        let rollback_slot = Arc::new(parking_lot::Mutex::new(None));
        let shutdown = Arc::new(tokio::sync::Notify::new());
        register_app_lifecycle_commands(
            &router,
            rollback_slot,
            Arc::clone(&shutdown),
            Arc::new(crate::host::config::FerrumConfig::default()),
        );

        let handler = router.handlers.lock().get("app:quit").cloned().unwrap();
        assert_eq!(
            handler(serde_json::json!({})).unwrap(),
            serde_json::json!({ "ok": true })
        );
        tokio::time::timeout(std::time::Duration::from_millis(100), shutdown.notified())
            .await
            .expect("app:quit must wake the Main shutdown path");
    }

    #[test]
    fn metadata_uses_loaded_application_identity() {
        let router = Arc::new(FerrumIpcRouter::new());
        let mut config = crate::host::config::FerrumConfig::default();
        config.app.name = "Orbit Notes".into();
        config.app.version = "2.4.1".into();
        config.bundle_id = Some("dev.orbit.notes".into());
        register_app_lifecycle_commands(
            &router,
            Arc::new(parking_lot::Mutex::new(None)),
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(config),
        );

        let handler = router.handlers.lock().get("app:metadata").cloned().unwrap();
        assert_eq!(
            handler(serde_json::json!({})).unwrap(),
            serde_json::json!({
                "name": "Orbit Notes",
                "version": "2.4.1",
                "identifier": "dev.orbit.notes"
            })
        );
    }

    #[test]
    fn path_rejects_unknown_names() {
        let router = Arc::new(FerrumIpcRouter::new());
        register_app_lifecycle_commands(
            &router,
            Arc::new(parking_lot::Mutex::new(None)),
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(crate::host::config::FerrumConfig::default()),
        );
        let handler = router.handlers.lock().get("app:path").cloned().unwrap();
        let error = handler(serde_json::json!({ "name": "credentials" })).unwrap_err();
        assert_eq!(error["err"], "unsupported application path: credentials");
    }
}

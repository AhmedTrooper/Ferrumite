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
    shutdown_requested: Arc<std::sync::atomic::AtomicBool>,
    config: Arc<crate::host::config::FerrumConfig>,
    relaunch_request: Arc<parking_lot::Mutex<Option<Vec<String>>>>,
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

    let quit_shutdown = Arc::clone(&shutdown_notifier);
    let quit_requested = Arc::clone(&shutdown_requested);
    router.register_command("app:quit".to_string(), move |_args| {
        quit_requested.store(true, std::sync::atomic::Ordering::Release);
        quit_shutdown.notify_one();
        Ok(serde_json::json!({ "ok": true }))
    });

    let relaunch_shutdown = Arc::clone(&shutdown_notifier);
    let relaunch_requested = Arc::clone(&shutdown_requested);
    router.register_command("app:relaunch".to_string(), move |args| {
        let argv = validate_relaunch_args(&args)?;
        let mut pending = relaunch_request.lock();
        if pending.is_some() {
            return Err(serde_json::json!({ "err": "application relaunch already requested" }));
        }
        *pending = Some(argv);
        relaunch_requested.store(true, std::sync::atomic::Ordering::Release);
        relaunch_shutdown.notify_one();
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

const MAX_RELAUNCH_ARGS: usize = 64;
const MAX_RELAUNCH_ARG_BYTES: usize = 4 * 1024;
const MAX_RELAUNCH_TOTAL_BYTES: usize = 64 * 1024;

fn validate_relaunch_args(args: &serde_json::Value) -> Result<Vec<String>, serde_json::Value> {
    let values = args.get("args").and_then(serde_json::Value::as_array);
    let Some(values) = values else {
        return Ok(Vec::new());
    };
    if values.len() > MAX_RELAUNCH_ARGS {
        return Err(serde_json::json!({ "err": "too many relaunch arguments" }));
    }
    let mut total = 0usize;
    let mut argv = Vec::with_capacity(values.len());
    for value in values {
        let arg = value
            .as_str()
            .ok_or_else(|| serde_json::json!({ "err": "relaunch arguments must be strings" }))?;
        if arg.len() > MAX_RELAUNCH_ARG_BYTES {
            return Err(serde_json::json!({ "err": "relaunch argument exceeds 4 KiB" }));
        }
        total = total.saturating_add(arg.len());
        if total > MAX_RELAUNCH_TOTAL_BYTES {
            return Err(serde_json::json!({ "err": "relaunch arguments exceed 64 KiB" }));
        }
        argv.push(arg.to_string());
    }
    Ok(argv)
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
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            Arc::new(crate::host::config::FerrumConfig::default()),
            Arc::new(parking_lot::Mutex::new(None)),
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
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            Arc::new(config),
            Arc::new(parking_lot::Mutex::new(None)),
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
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            Arc::new(crate::host::config::FerrumConfig::default()),
            Arc::new(parking_lot::Mutex::new(None)),
        );
        let handler = router.handlers.lock().get("app:path").cloned().unwrap();
        let error = handler(serde_json::json!({ "name": "credentials" })).unwrap_err();
        assert_eq!(error["err"], "unsupported application path: credentials");
    }

    #[test]
    fn relaunch_arguments_are_bounded_and_string_only() {
        assert_eq!(
            validate_relaunch_args(&serde_json::json!({ "args": ["--safe", "value"] })).unwrap(),
            vec!["--safe", "value"]
        );
        assert!(validate_relaunch_args(&serde_json::json!({ "args": [42] })).is_err());
        assert!(
            validate_relaunch_args(&serde_json::json!({
                "args": vec!["x"; MAX_RELAUNCH_ARGS + 1]
            }))
            .is_err()
        );
        assert!(
            validate_relaunch_args(&serde_json::json!({
                "args": ["x".repeat(MAX_RELAUNCH_ARG_BYTES + 1)]
            }))
            .is_err()
        );
    }
}

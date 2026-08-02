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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn quit_notifies_the_main_shutdown_path() {
        let router = Arc::new(FerrumIpcRouter::new());
        let rollback_slot = Arc::new(parking_lot::Mutex::new(None));
        let shutdown = Arc::new(tokio::sync::Notify::new());
        register_app_lifecycle_commands(&router, rollback_slot, Arc::clone(&shutdown));

        let handler = router.handlers.lock().get("app:quit").cloned().unwrap();
        assert_eq!(
            handler(serde_json::json!({})).unwrap(),
            serde_json::json!({ "ok": true })
        );
        tokio::time::timeout(std::time::Duration::from_millis(100), shutdown.notified())
            .await
            .expect("app:quit must wake the Main shutdown path");
    }
}

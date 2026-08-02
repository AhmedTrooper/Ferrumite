//! `app:mark-boot-good` invoke command handler (P-20).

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
}

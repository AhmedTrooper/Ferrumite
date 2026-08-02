//! `shell:*` invoke command handlers.

use super::*;

/// Register `shell:open-url`, `shell:open-path`, and `shell:show-in-folder` invoke commands.
pub fn register_shell_commands(
    router: &Arc<FerrumIpcRouter>,
    os: &Arc<ferrum_os::OsServices>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    use ferrum_ipc_protocol::messages::{
        ShellOpenPathRequest, ShellOpenUrlRequest, ShellShowInFolderRequest,
    };

    fn shell_err(e: impl std::fmt::Display) -> serde_json::Value {
        serde_json::json!({ "err": format!("{e}") })
    }

    let shell = Arc::clone(&os.shell);

    // ── shell:open-url ──
    let open_url_handler = {
        let shell = Arc::clone(&shell);
        let enforcer = Arc::clone(enforcer);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShellOpenUrlRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let trimmed = req.url.trim();

            // Scheme validation: open-url is strictly for web/email links (http, https, mailto).
            // Reject file://, javascript:, data:, command execution schemes, etc.
            let lower = trimmed.to_lowercase();
            if lower.starts_with("file:")
                || lower.starts_with("javascript:")
                || lower.starts_with("data:")
                || lower.starts_with("shell:")
                || lower.starts_with("cmd:")
                || lower.starts_with("powershell:")
            {
                return Err(serde_json::json!({ "err": "Permission denied: shell:open-url" }));
            }

            // Verify with capability enforcer
            let is_allowed = enforcer.verify_network_permission("shell:open-url", trimmed, "GET")
                || enforcer.verify_generic_permission("shell:open-url");
            if !is_allowed {
                return Err(serde_json::json!({ "err": "Permission denied: shell:open-url" }));
            }

            shell.open_url(trimmed).map_err(shell_err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    // ── shell:open-path ──
    let open_path_handler = {
        let shell = Arc::clone(&shell);
        let enforcer = Arc::clone(enforcer);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShellOpenPathRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;

            let is_allowed = enforcer.verify_path_permission("shell:open-path", &req.path)
                || enforcer.verify_generic_permission("shell:open-path");
            if !is_allowed {
                return Err(serde_json::json!({ "err": "Permission denied: shell:open-path" }));
            }

            let path = std::path::Path::new(&req.path);
            shell.open_path(path).map_err(shell_err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    // ── shell:show-in-folder ──
    let show_in_folder_handler = {
        let shell = Arc::clone(&shell);
        let enforcer = Arc::clone(enforcer);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShellShowInFolderRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;

            let is_allowed = enforcer.verify_path_permission("shell:show-in-folder", &req.path)
                || enforcer.verify_path_permission("shell:open-path", &req.path)
                || enforcer.verify_generic_permission("shell:show-in-folder")
                || enforcer.verify_generic_permission("shell:open-path");
            if !is_allowed {
                return Err(
                    serde_json::json!({ "err": "Permission denied: shell:show-in-folder" }),
                );
            }

            let path = std::path::Path::new(&req.path);
            shell.show_in_folder(path).map_err(shell_err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    router.register_command("shell:open-url".into(), open_url_handler);
    router.register_command("shell:open-path".into(), open_path_handler);
    router.register_command("shell:show-in-folder".into(), show_in_folder_handler);
}

//! `os:*` invoke command handlers (notifications, dialogs, clipboard, info, env).

use super::*;

/// Register all `os:notification:*`, `os:dialog:*`, `os:clipboard:*`,
/// `os:platform`, `os:arch`, `os:hostname`, `os:homedir`, `os:tmpdir`,
/// `os:cpus`, `os:type`, `os:release`, `os:totalmem`, `os:freemem`,
/// `os:uptime`, and `os:env:read` invoke commands on the router.
/// Handlers are synchronous because every underlying native API is
/// synchronous — we keep them on a short-lived current-thread Tokio
/// runtime to satisfy the `register_command` async API.
pub fn register_os_commands(
    router: &Arc<FerrumIpcRouter>,
    os: &Arc<ferrum_os::OsServices>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    use ferrum_ipc_protocol::messages::{
        ClipboardWriteImageRequest, ClipboardWriteTextRequest, DialogMessageChoice,
        DialogMessageRequest, DialogOpenFileRequest, DialogSaveFileRequest,
        NotificationCancelRequest, NotificationSendRequest,
    };

    fn path_err(e: impl std::fmt::Display) -> serde_json::Value {
        serde_json::json!({ "err": format!("{e}") })
    }

    let os_notif = Arc::clone(&os.notifications);

    // ── Notifications ──
    let send_handler = {
        let os_notif = Arc::clone(&os_notif);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: NotificationSendRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let icon = req.icon.as_deref().map(std::path::PathBuf::from);
            let actions: Vec<ferrum_os::NotificationAction> = req
                .actions
                .into_iter()
                .map(|a| ferrum_os::NotificationAction {
                    id: a.id,
                    label: a.label,
                })
                .collect();
            let spec = ferrum_os::NotificationSpec {
                title: req.title,
                body: req.body,
                icon,
                timeout_ms: req.timeout_ms,
                actions,
                app_identifier: req.app_identifier,
                summary: req.summary,
            };
            let handle = os_notif.send(spec).map_err(path_err)?;
            Ok(serde_json::json!({
                "ok": true,
                "notification_id": handle.id().to_string(),
            }))
        }
    };

    let cancel_handler = {
        let os_notif = Arc::clone(&os_notif);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: NotificationCancelRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad uuid: {e}") }))?;
            let id = uuid::Uuid::parse_str(&req.notification_id)
                .map_err(|e| serde_json::json!({ "err": format!("bad uuid: {e}") }))?;
            os_notif.cancel(id);
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    // ── Dialogs ──
    let dialogs = Arc::clone(&os.dialogs);

    let open_file_handler = {
        let dialogs = Arc::clone(&dialogs);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: DialogOpenFileRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let opts = translate_open_file_opts(&req);
            if req.multiple {
                let result = dialogs.open_files(opts).map_err(path_err)?;
                Ok(match result {
                    Some(paths) => serde_json::json!({
                        "ok": true,
                        "paths": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
                    }),
                    None => serde_json::json!({ "ok": true, "paths": null }),
                })
            } else {
                let result = dialogs.open_file(opts).map_err(path_err)?;
                Ok(match result {
                    Some(p) => serde_json::json!({ "ok": true, "path": p.to_string_lossy() }),
                    None => serde_json::json!({ "ok": true, "path": null }),
                })
            }
        }
    };

    let open_folder_handler = {
        let dialogs = Arc::clone(&dialogs);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let _req: DialogOpenFileRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let opts = ferrum_os::OpenFolderOpts {
                title: _req.title.clone(),
                initial_directory: _req.initial_dir.as_deref().map(std::path::PathBuf::from),
            };
            let result = dialogs.open_folder(opts).map_err(path_err)?;
            Ok(match result {
                Some(p) => serde_json::json!({ "ok": true, "path": p.to_string_lossy() }),
                None => serde_json::json!({ "ok": true, "path": null }),
            })
        }
    };

    let save_file_handler = {
        let dialogs = Arc::clone(&dialogs);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: DialogSaveFileRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let opts = ferrum_os::SaveFileOpts {
                title: req.title,
                initial_directory: req.initial_dir.as_deref().map(std::path::PathBuf::from),
                initial_file_name: req.initial_file,
                filters: req
                    .filters
                    .into_iter()
                    .map(|f| translate_filter(&f))
                    .collect(),
                default_extension: req.default_extension,
            };
            let result = dialogs.save_file(opts).map_err(path_err)?;
            Ok(match result {
                Some(p) => serde_json::json!({ "ok": true, "path": p.to_string_lossy() }),
                None => serde_json::json!({ "ok": true, "path": null }),
            })
        }
    };

    let message_handler = {
        let dialogs = Arc::clone(&dialogs);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: DialogMessageRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let opts = ferrum_os::MessageOpts {
                title: req.title,
                message: req.message,
                level: req.level.map(|l| match l {
                    ferrum_ipc_protocol::messages::DialogLevel::Info => {
                        ferrum_os::MessageLevelKind::Info
                    }
                    ferrum_ipc_protocol::messages::DialogLevel::Warning => {
                        ferrum_os::MessageLevelKind::Warning
                    }
                    ferrum_ipc_protocol::messages::DialogLevel::Error => {
                        ferrum_os::MessageLevelKind::Error
                    }
                }),
                buttons: req.buttons,
                default_button: req.default_button,
                cancel_button: req.cancel_button,
            };
            let result = dialogs.message(opts).map_err(path_err)?;
            let choice = match result {
                ferrum_os::MessageResponse::Ok => DialogMessageChoice::Ok,
                ferrum_os::MessageResponse::Cancel => DialogMessageChoice::Cancel,
                ferrum_os::MessageResponse::Custom(label) => {
                    return Ok(serde_json::json!({
                        "ok": true,
                        "choice": "custom",
                        "label": label,
                    }));
                }
            };
            Ok(serde_json::json!({
                "ok": true,
                "choice": match choice {
                    DialogMessageChoice::Ok => "ok",
                    DialogMessageChoice::Cancel => "cancel",
                    DialogMessageChoice::Custom => unreachable!(),
                },
            }))
        }
    };

    // ── Clipboard ──
    let clipboard = Arc::clone(&os.clipboard);

    let read_text_handler = {
        let clipboard = Arc::clone(&clipboard);
        move |_args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let value = clipboard.read_text().map_err(path_err)?;
            Ok(serde_json::json!({ "ok": true, "value": value }))
        }
    };

    let write_text_handler = {
        let clipboard = Arc::clone(&clipboard);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ClipboardWriteTextRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            clipboard.write_text(&req.value).map_err(path_err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    let clear_text_handler = {
        let clipboard = Arc::clone(&clipboard);
        move |_args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            clipboard.clear_text().map_err(path_err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    let read_image_handler = {
        let clipboard = Arc::clone(&clipboard);
        move |_args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let img = clipboard.read_image().map_err(path_err)?;
            Ok(match img {
                Some(i) => {
                    let (w, h, b64) = i.to_wire();
                    serde_json::json!({
                        "ok": true,
                        "image": { "width": w, "height": h, "rgba_base64": b64 },
                    })
                }
                None => serde_json::json!({ "ok": true, "image": null }),
            })
        }
    };

    let write_image_handler = {
        let clipboard = Arc::clone(&clipboard);
        let config = Arc::clone(&os.config);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ClipboardWriteImageRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let img = ferrum_os::ClipboardImage::from_wire(
                req.width,
                req.height,
                &req.rgba_base64,
                &config,
            )
            .map_err(path_err)?;
            clipboard.write_image(&img).map_err(path_err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    let router_for_register = Arc::clone(router);

    // ── OS info & environment. These handlers are intentionally
    // pure-side-effect: they expose cross-platform introspection
    // (Node `os` parity) without touching the filesystem, network, or
    // OS processes. The enforcer gates `os:env:read` because env vars
    // can leak secrets (tokens, paths, CI keys). ──
    router_for_register.register_command("os:platform".into(), |_args| {
        Ok(serde_json::json!({ "ok": true, "platform": std::env::consts::OS }))
    });
    router_for_register.register_command("os:arch".into(), |_args| {
        Ok(serde_json::json!({ "ok": true, "arch": std::env::consts::ARCH }))
    });
    router_for_register.register_command("os:type".into(), |_args| {
        // Node's `os.type()` returns the kernel name. We mirror that
        // by hand: `std::env::consts::OS` is "linux"/"darwin"/"windows"
        // which is close enough for cross-platform use, but Node also
        // returns "Linux"/"Darwin"/"Windows_NT" depending on build.
        let t = match std::env::consts::OS {
            "linux" => "Linux",
            "macos" => "Darwin",
            "windows" => "Windows_NT",
            other => other,
        };
        Ok(serde_json::json!({ "ok": true, "type": t }))
    });
    router_for_register.register_command("os:release".into(), |_args| {
        // stdlib has no cross-platform release string. Fall back to
        // `uname -r` on unix, `os` constant on Windows. Even when not
        // exact, the value is stable per-build and safe to expose.
        #[cfg(unix)]
        let release = {
            use std::process::Command;
            Command::new("uname")
                .arg("-r")
                .output()
                .ok()
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| std::env::consts::OS.to_string())
        };
        #[cfg(not(unix))]
        let release = std::env::consts::OS.to_string();
        Ok(serde_json::json!({ "ok": true, "release": release }))
    });
    router_for_register.register_command("os:hostname".into(), |_args| {
        // Cross-platform: prefer HOSTNAME / COMPUTERNAME env vars
        // (cheap, no syscall). Fall back to libc::gethostname on unix.
        let hostname = std::env::var("HOSTNAME")
            .or_else(|_| std::env::var("COMPUTERNAME"))
            .unwrap_or_else(|_| {
                #[cfg(unix)]
                {
                    let mut buf = [0u8; 256];
                    let ret = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut _, buf.len()) };
                    if ret == 0 {
                        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                        String::from_utf8_lossy(&buf[..len]).into_owned()
                    } else {
                        "unknown".to_string()
                    }
                }
                #[cfg(not(unix))]
                {
                    "unknown".to_string()
                }
            });
        Ok(serde_json::json!({ "ok": true, "hostname": hostname }))
    });
    router_for_register.register_command("os:homedir".into(), |_args| {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        Ok(serde_json::json!({ "ok": true, "homedir": home }))
    });
    router_for_register.register_command("os:tmpdir".into(), |_args| {
        let tmp = std::env::temp_dir().to_string_lossy().into_owned();
        Ok(serde_json::json!({ "ok": true, "tmpdir": tmp }))
    });
    router_for_register.register_command("os:cpus".into(), |_args| {
        let n = std::thread::available_parallelism()
            .map(|n| n.get() as u64)
            .unwrap_or(1);
        Ok(serde_json::json!({ "ok": true, "cpus": n, "model": std::env::consts::ARCH }))
    });
    router_for_register.register_command("os:totalmem".into(), |_args| {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        Ok(serde_json::json!({ "ok": true, "total_bytes": sys.total_memory() }))
    });
    router_for_register.register_command("os:freemem".into(), |_args| {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        Ok(serde_json::json!({ "ok": true, "free_bytes": sys.available_memory() }))
    });
    router_for_register.register_command("os:uptime".into(), |_args| {
        // `sysinfo::System::uptime()` is a static method that reads
        // `/proc/uptime` (Linux), `sysctl kern.boottime` (macOS), or
        // `GetTickCount64` (Windows) — it does not require a
        // `System` instance.
        let secs = sysinfo::System::uptime();
        Ok(serde_json::json!({ "ok": true, "uptime_secs": secs }))
    });
    let env_enforcer = Arc::clone(enforcer);
    router_for_register.register_command("os:env:read".into(), move |args| {
        let name = match args.get("name").and_then(|v| v.as_str()) {
            Some(s) => s.to_string(),
            None => return Err(serde_json::json!({ "err": "missing string field 'name'" })),
        };
        if !env_enforcer.verify_path_permission("os:env:read", &name) {
            return Err(serde_json::json!({
                "err": format!("Permission denied for env var: {}", name)
            }));
        }
        match std::env::var(&name) {
            Ok(value) => Ok(serde_json::json!({ "ok": true, "name": name, "value": value })),
            Err(_) => Ok(serde_json::json!({ "ok": true, "name": name, "value": null })),
        }
    });

    router_for_register.register_command("os:notification:send".into(), send_handler);
    router_for_register.register_command("os:notification:cancel".into(), cancel_handler);
    router_for_register.register_command("os:dialog:open-file".into(), open_file_handler);
    router_for_register.register_command("os:dialog:open-folder".into(), open_folder_handler);
    router_for_register.register_command("os:dialog:save-file".into(), save_file_handler);
    router_for_register.register_command("os:dialog:message".into(), message_handler);
    router_for_register.register_command("os:clipboard:read-text".into(), read_text_handler);
    router_for_register.register_command("os:clipboard:write-text".into(), write_text_handler);
    router_for_register.register_command("os:clipboard:clear-text".into(), clear_text_handler);
    router_for_register.register_command("os:clipboard:read-image".into(), read_image_handler);
    router_for_register.register_command("os:clipboard:write-image".into(), write_image_handler);
}

pub(crate) fn translate_open_file_opts(
    req: &ferrum_ipc_protocol::messages::DialogOpenFileRequest,
) -> ferrum_os::OpenFileOpts {
    ferrum_os::OpenFileOpts {
        title: req.title.clone(),
        initial_directory: req.initial_dir.as_deref().map(std::path::PathBuf::from),
        initial_file_name: req.initial_file.clone(),
        filters: req.filters.iter().map(translate_filter).collect(),
    }
}

pub(crate) fn translate_filter(
    f: &ferrum_ipc_protocol::messages::DialogFilter,
) -> ferrum_os::DialogFilter {
    ferrum_os::DialogFilter {
        name: f.name.clone(),
        extensions: f.extensions.clone(),
    }
}

/// Drain notification events from the service and forward each one as
/// a `MessageType::NotificationEvent` packet to the App process. The
/// App process's `dispatch_packet_to_webview` translates the packet
/// into a `ferrum-notification-event` CustomEvent.
pub fn install_notification_event_forwarder(
    router: &Arc<FerrumIpcRouter>,
    os: &Arc<ferrum_os::OsServices>,
) {
    use ferrum_ipc_protocol::messages::{
        MessageHeader, MessageType, NotificationEventKind, NotificationEventPayload,
    };

    let Some(rx) = os.notifications.take_event_receiver() else {
        tracing::warn!("notification event receiver already taken; skipping forwarder");
        return;
    };

    let router = Arc::clone(router);
    // Spawn a dedicated OS thread to block on the sync channel (the
    // IPC handlers live on async tasks and blocking them would risk
    // stalling the event loop on a slow consumer).
    std::thread::Builder::new()
        .name("ferrum-os-notification-forwarder".into())
        .spawn(move || {
            while let Ok(event) = rx.recv() {
                let (notification_id, kind, action_id, reason) = match event {
                    ferrum_os::NotificationEvent::ActionInvoked { id, action_id } => (
                        id.to_string(),
                        NotificationEventKind::ActionInvoked,
                        Some(action_id),
                        None,
                    ),
                    ferrum_os::NotificationEvent::Closed { id, reason } => (
                        id.to_string(),
                        NotificationEventKind::Closed,
                        None,
                        Some(reason.as_wire().to_string()),
                    ),
                };
                let payload = NotificationEventPayload {
                    notification_id,
                    kind,
                    action_id,
                    reason,
                };
                let body = match serde_json::to_vec(&payload) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                let header =
                    MessageHeader::new(MessageType::NotificationEvent, 0, 0, 0, body.len() as u32);
                let router = Arc::clone(&router);
                tokio::spawn(async move {
                    use crate::ipc::ProcessIdentity;
                    let _ = router
                        .dispatch_packet(ProcessIdentity::App, &header, &body)
                        .await;
                });
            }
        })
        .expect("spawn notification forwarder");
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

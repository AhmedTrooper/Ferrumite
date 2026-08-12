//! `tray:*` bridge commands (P-06).
//!
//! Forwards to the App process over `WindowCommand` packets so JS can
//! opt into the tray at runtime without touching the
//! `keep_alive_on_window_all_closed` config flag.

use super::*;
use base64::Engine as _;

/// Register the bridge invoke commands for the system tray (P-06).
///
/// This is a thin layer over `MessageType::WindowCommand` so JS can
/// opt into the tray at runtime without touching the
/// `keep_alive_on_window_all_closed` config flag. The actual
/// `TrayIcon` lives in the App process — we just forward a
/// `WindowCommand` with `window_label = "*"` so the App's dispatch
/// can route it to the global tray handler (instead of any specific
/// window).
pub fn register_tray_bridge_commands(router: &Arc<FerrumIpcRouter>) {
    let r_init = Arc::clone(router);
    router.register_command("tray:init".to_string(), move |_args: serde_json::Value| {
        let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
            window_label: "*".to_string(),
            command: "tray:init".to_string(),
            args: serde_json::json!({}),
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
        let r_clone = Arc::clone(&r_init);
        // `dispatch_packet` is async; the router handler is sync, so
        // we drive the future on a worker thread that owns its own
        // current-thread runtime. Mirrors the pattern other
        // forwarding commands use in this module.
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
            .map_err(|_| serde_json::json!({ "err": "tray:init thread died" }))?
            .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
        Ok(serde_json::json!({ "ok": true }))
    });

    let r_tooltip = Arc::clone(router);
    router.register_command(
        "tray:set-tooltip".to_string(),
        move |args: serde_json::Value| {
            let tooltip = args
                .get("tooltip")
                .and_then(|v| v.as_str())
                .ok_or_else(|| serde_json::json!({ "err": "missing string 'tooltip'" }))?
                .to_string();
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "tray:set-tooltip".to_string(),
                args: serde_json::json!({ "tooltip": tooltip }),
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
            let r_clone = Arc::clone(&r_tooltip);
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
                .map_err(|_| serde_json::json!({ "err": "tray:set-tooltip thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );

    let r_icon = Arc::clone(router);
    router.register_command(
        "tray:set-icon".to_string(),
        move |args: serde_json::Value| {
            // P-16: support PNG path + raw RGBA with width/height, with size caps
            let path_opt = args.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
            let rgba_opt = args.get("rgba").and_then(|v| v.as_str()).map(|s| s.to_string());
            let width_opt = args.get("width").and_then(|v| v.as_u64());
            let height_opt = args.get("height").and_then(|v| v.as_u64());

            if path_opt.is_none() && rgba_opt.is_none() {
                return Err(serde_json::json!({ "err": "tray:set-icon requires 'path' or 'rgba' + 'width'/'height'" }));
            }
            if let Some(p) = &path_opt {
                if p.is_empty() || p.len() > 4096 {
                    return Err(serde_json::json!({ "err": "tray:set-icon: invalid 'path' length" }));
                }
                let lower = p.to_ascii_lowercase();
                if !(lower.ends_with(".png") || lower.ends_with(".ico") || lower.ends_with(".jpg") || lower.ends_with(".jpeg")) {
                    return Err(serde_json::json!({ "err": "tray:set-icon: 'path' must be PNG/ICO/JPG" }));
                }
            }
            if let Some(rgba) = &rgba_opt {
                let width = width_opt.ok_or_else(|| serde_json::json!({ "err": "tray:set-icon: 'width' required with 'rgba'" }))?;
                let height = height_opt.ok_or_else(|| serde_json::json!({ "err": "tray:set-icon: 'height' required with 'rgba'" }))?;
                if width == 0 || height == 0 || width > 512 || height > 512 {
                    return Err(serde_json::json!({ "err": "tray:set-icon: width/height must be 1..512" }));
                }
                // Validate base64 decodes to width*height*4
                let decoded_len = base64::engine::general_purpose::STANDARD
                    .decode(rgba)
                    .map(|b| b.len() as u64)
                    .unwrap_or(0);
                let expected = width * height * 4;
                if decoded_len != expected {
                    return Err(serde_json::json!({ "err": format!("tray:set-icon: rgba len {decoded_len} != {expected} (w*h*4)") }));
                }
                if decoded_len > 1024 * 1024 {
                    return Err(serde_json::json!({ "err": "tray:set-icon: rgba exceeds 1MiB cap" }));
                }
            }
            let mut fwd = serde_json::Map::new();
            if let Some(p) = path_opt {
                fwd.insert("path".to_string(), serde_json::Value::String(p));
            }
            if let Some(rgba) = rgba_opt {
                fwd.insert("rgba".to_string(), serde_json::Value::String(rgba));
                fwd.insert("width".to_string(), serde_json::Value::Number(serde_json::Number::from(width_opt.unwrap())));
                fwd.insert("height".to_string(), serde_json::Value::Number(serde_json::Number::from(height_opt.unwrap())));
            }
            // Back-compat: keep 'size' if caller sent it without width/height
            if let Some(s) = args.get("size").and_then(|v| v.as_u64()) {
                fwd.insert("size".to_string(), serde_json::Value::Number(serde_json::Number::from(s)));
            }
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "tray:set-icon".to_string(),
                args: serde_json::Value::Object(fwd),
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
            let r_clone = Arc::clone(&r_icon);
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
                .map_err(|_| serde_json::json!({ "err": "tray:set-icon thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );

    let r_menu = Arc::clone(router);
    router.register_command(
        "tray:set-menu".to_string(),
        move |args: serde_json::Value| {
            let items = args
                .get("items")
                .ok_or_else(|| serde_json::json!({ "err": "missing 'items'" }))?
                .clone();
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "tray:set-menu".to_string(),
                args: serde_json::json!({ "items": items }),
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
            let r_clone = Arc::clone(&r_menu);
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
                .map_err(|_| serde_json::json!({ "err": "tray:set-menu thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

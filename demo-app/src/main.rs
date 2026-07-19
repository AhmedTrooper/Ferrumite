use std::path::PathBuf;

use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_core::command;
use ferrum_plugin_api::capabilities::CapabilityMask;
use ferrum_plugin_api::context::PluginContext;
use ferrum_plugin_api::plugin::FerrumPlugin;
use ferrum_plugin_fs::FsPlugin;

/// Typed command handler exercised by `window.ferrum.invoke('greet', { name })`
/// and `window.ferrum.invoke('greet_optional', {})`. The
/// `#[ferrum_core::command]` macro generates the
/// `fn(args: serde_json::Value) -> Result<Value, Value>` wrapper used
/// by `App::builder().invoke_handler` (P-07).
#[command]
fn greet(name: String) -> Result<String, String> {
    Ok(format!(
        "Hello, {name}! Welcome to your new Ferrumite application."
    ))
}

/// Demonstrates `Option<T>` arg support: missing or null becomes `None`.
#[command]
fn greet_optional(name: Option<String>) -> Result<String, String> {
    Ok(match name {
        Some(n) => format!("Hello, {n}!"),
        None => "Hello, stranger!".to_string(),
    })
}

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    println!("[demo-app] Starting Ferrumite application...");

    // Mount the file-system plugin against the demo-app's own working
    // directory. `on_load` is invoked synchronously here so the
    // lifecycle hooks always run on app start, matching what the
    // wasmtime host will do once it is wired up.
    let fs_base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let plugin = FsPlugin::new(fs_base.clone());
    plugin.on_load(PluginContext::new(
        /* plugin_id */ 0x_f5_5b_d1,
        /* token      */ 0x_de_ad_be_ef,
        /* caps       */ CapabilityMask(0),
    ));

    // Hold the plugin so `on_unload` runs at process exit via Drop.
    let _plugin_keep_alive = Box::new(plugin);

    let window = WindowBuilder::new()
        .title("demo-app")
        .inner_size(1024.0, 768.0)
        .resizable(true);

    let fs_base_for_list = fs_base.clone();
    let fs_base_for_read = fs_base.clone();
    let fs_base_for_stat = fs_base.clone();
    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        .invoke_handler("greet", greet)
        .invoke_handler("greet_optional", greet_optional)
        .invoke_handler("fs:list-dir", move |args| {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            match ferrum_plugin_fs::list_dir(&fs_base_for_list, rel) {
                Ok(entries) => serde_json::json!({ "ok": true, "entries": entries }),
                Err(e) => serde_json::json!({ "ok": false, "err": e }),
            }
        })
        .invoke_handler("fs:read-text", move |args| {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match ferrum_plugin_fs::read_text_file(&fs_base_for_read, rel) {
                Ok(body) => serde_json::json!({ "ok": true, "body": body }),
                Err(e) => serde_json::json!({ "ok": false, "err": e }),
            }
        })
        .gated_invoke_handler("fs:write-text", "fs:write", {
            let fs_base = fs_base.clone();
            move |args| {
                let rel = match args.get("path").and_then(|v| v.as_str()) {
                    Some(p) if !p.is_empty() => p,
                    _ => return serde_json::json!({ "ok": false, "err": { "kind": "invalid_args", "message": "missing or empty 'path' string" } }),
                };
                let content = match args.get("content").and_then(|v| v.as_str()) {
                    Some(c) => c,
                    None => return serde_json::json!({ "ok": false, "err": { "kind": "invalid_args", "message": "missing 'content' string" } }),
                };
                match ferrum_plugin_fs::write_text_file(&fs_base, rel, content.to_string()) {
                    Ok(_) => serde_json::json!({ "ok": true }),
                    Err(e) => serde_json::json!({ "ok": false, "err": e }),
                }
            }
        })
        .gated_invoke_handler("fs:write-bytes", "fs:write", {
            let fs_base = fs_base.clone();
            move |args| {
                let rel = match args.get("path").and_then(|v| v.as_str()) {
                    Some(p) if !p.is_empty() => p,
                    _ => return serde_json::json!({ "ok": false, "err": { "kind": "invalid_args", "message": "missing or empty 'path' string" } }),
                };
                let bytes = match args.get("bytes").and_then(|v| v.as_str()) {
                    Some(b) => {
                        use base64::prelude::*;
                        match BASE64_STANDARD.decode(b) {
                            Ok(decoded) => decoded,
                            Err(e) => return serde_json::json!({ "ok": false, "err": { "kind": "invalid_args", "message": format!("invalid standard base64: {}", e) } }),
                        }
                    },
                    None => return serde_json::json!({ "ok": false, "err": { "kind": "invalid_args", "message": "missing 'bytes' standard base64 string" } }),
                };
                match ferrum_plugin_fs::write_bytes(&fs_base, rel, bytes) {
                    Ok(_) => serde_json::json!({ "ok": true }),
                    Err(e) => serde_json::json!({ "ok": false, "err": e }),
                }
            }
        })
        .invoke_handler("fs:stat", move |args| {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match ferrum_plugin_fs::stat(&fs_base_for_stat, rel) {
                Ok(s) => serde_json::json!({ "ok": true, "stat": s }),
                Err(e) => serde_json::json!({ "ok": false, "err": e }),
            }
        })
        .build()
        .await?;

    println!("[demo-app] Application event loop active.");
    app.run()
}

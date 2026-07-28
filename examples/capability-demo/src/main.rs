//! `capability-demo` — exercises Ferrumite's multi-window + capability
//! enforcer + invoke pipeline in one minimal app.
//!
//! What this demo proves (P-37):
//!   1. Main window + lazy-spawn `settings` window via `window:create`
//!   2. Capability-gated invoke handlers (`demo:fs-read`,
//!      `demo:updater-check`) — calling them without the matching
//!      permission returns "Permission denied" instead of the result
//!   3. Bridge drift detection — both handlers and the JS shim surface
//!      use the same command names; bridge-contract catches divergence
//!
//! Keep this example small. Adding real `fs:read` plugin wiring would
//! require an out-of-tree wasm32-wasip1 build of `ferrum-plugin-fs`,
//! which is D8 work. The handlers here use the same enforcer pathway
//! the plugin mesh would; they just live in-process.

use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_core::command;
use serde::Serialize;

/// Trivial IPC — proves the JS→Rust invoke path is wired without
/// any permission gate. Useful as a smoke check after the bridge
/// or shim changes.
#[command]
fn greet(name: String) -> Result<String, String> {
    Ok(format!("Hello, {name}! From the capability demo."))
}

/// Build metadata the settings window displays. No permission gate —
/// this is intentionally free so we can prove the gated vs ungated
/// paths look identical from the JS side until denied.
#[derive(Serialize)]
struct AppInfo {
    name: &'static str,
    version: &'static str,
    handlers: &'static [&'static str],
}

#[command]
fn app_info() -> Result<AppInfo, String> {
    Ok(AppInfo {
        name: "capability-demo",
        version: env!("CARGO_PKG_VERSION"),
        handlers: &["greet", "app_info", "read_demo_file", "updater_dry_run"],
    })
}

/// Capability-gated `fs:read` demo. In a real app this would be a
/// plugin call into `ferrum-plugin-fs` running in a wasm sandbox;
/// here we read a file directly but the enforcer still gates the
/// invoke. The handler returns `Err` for non-UTF8 or too-large files
/// so the demo doesn't depend on a specific filesystem layout.
#[command]
fn read_demo_file(path: String) -> Result<String, String> {
    if path.len() > 4096 {
        return Err(format!("path too long: {} bytes", path.len()));
    }
    match std::fs::read_to_string(&path) {
        Ok(contents) => {
            let preview: String = contents.chars().take(2048).collect();
            Ok(format!(
                "OK: read {} bytes from {}\n---\n{}",
                contents.len(),
                path,
                preview
            ))
        }
        Err(e) => Err(format!("read failed: {e}")),
    }
}

/// Capability-gated updater dry-run. In a real app this calls
/// `ferrum_updater::check_for_update(...)` over the proxy client
/// and surfaces a manifest. The demo returns a deterministic
/// "no update" payload so it works offline and in CI.
#[derive(Serialize)]
struct UpdateCheck {
    current: &'static str,
    status: &'static str,
    manifest_url: Option<&'static str>,
    note: &'static str,
}

#[command]
fn updater_dry_run() -> Result<UpdateCheck, String> {
    Ok(UpdateCheck {
        current: env!("CARGO_PKG_VERSION"),
        status: "no-update",
        manifest_url: None,
        note: "Dry-run: no manifest fetched. Wire a real updater URL via ferrum.config.json -> updater.endpoint to enable.",
    })
}

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    println!("[capability-demo] starting…");

    let window = WindowBuilder::new()
        .label("main")
        .title("Capability Demo - Main")
        .inner_size(720.0, 540.0)
        .resizable(true);

    let app = App::builder()
        .with_window(window)
        .html_path("index.html")
        // Ungated: prove the basic invoke path works.
        .invoke_handler("greet", greet)
        .invoke_handler("app_info", app_info)
        // Gated: enforcer rejects the call if the matching
        // permission id isn't in ferrum.config.json's permissions.rules.
        .gated_invoke_handler("read_demo_file", "demo:fs-read", read_demo_file)
        .gated_invoke_handler("updater_dry_run", "demo:updater-check", updater_dry_run)
        .build()
        .await?;

    println!("[capability-demo] event loop active");
    app.run()
}

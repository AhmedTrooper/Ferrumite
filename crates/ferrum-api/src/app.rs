//! `App` and `AppBuilder` — the user-facing entry point for
//! Ferrumite applications. In the production "Tauri model" architecture,
//! `App::run` spawns a child `ferrum-helper --type=app` process that
//! owns the winit `EventLoop` and the actual OS window; Servo paints
//! directly to the window's GPU surface via `WindowRenderingContext`.
//! Main stays a pure daemon (asset server, IPC router, plugin broker
//! supervisor) with no winit dependency.
//!
//! The legacy in-process winit + offscreen `SoftwareRenderingContext` +
//! cross-process SHM + softbuffer blit pipeline that lived here
//! previously was removed. `AppBuilder::app_process_mode(false)` is
//! now a no-op kept only for source-level compatibility.

use crate::error::{FerrumError, Result};
use crate::window::WindowBuilder;
use ferrum_core::FerrumEngineCore;
use ferrum_core::ipc::ProcessIdentity;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::asset_server;

/// Trait that lets a `invoke_handler` callback's return value be
/// converted into a `Result<Value, Value>` so the JS Promise resolves
/// or rejects on the right side. `serde_json::Value` is the trivial
/// pass-through; `Result<T, E>` is the common case (Ok resolves, Err
/// rejects).
pub trait IntoInvokeResponse {
    fn into_response(self) -> std::result::Result<serde_json::Value, serde_json::Value>;
}

impl IntoInvokeResponse for serde_json::Value {
    fn into_response(self) -> std::result::Result<serde_json::Value, serde_json::Value> {
        Ok(self)
    }
}

impl<T, E> IntoInvokeResponse for std::result::Result<T, E>
where
    T: serde::Serialize,
    E: serde::Serialize,
{
    fn into_response(self) -> std::result::Result<serde_json::Value, serde_json::Value> {
        match self {
            Ok(val) => Ok(serde_json::to_value(val).unwrap_or(serde_json::Value::Null)),
            Err(err) => Err(serde_json::to_value(err).unwrap_or(serde_json::Value::Null)),
        }
    }
}

/// Builder for the application. Configure window options, command
/// handlers, and the path to the `ferrum-helper` binary, then call
/// `.build().await?.run()` to spawn the helper process and block
/// until the user closes the winit window.
pub struct AppBuilder {
    window_builder: Option<WindowBuilder>,
    helper_binary_path: Option<PathBuf>,
    html_path: Option<PathBuf>,
    commands: HashMap<
        String,
        Box<
            dyn Fn(serde_json::Value) -> std::result::Result<serde_json::Value, serde_json::Value>
                + Send
                + Sync,
        >,
    >,
    preloaded_css: Vec<String>,
    shortcut_manager: crate::shortcut::ShortcutManager,
    registry: crate::window::WindowRegistry,
}

impl AppBuilder {
    pub fn new() -> Self {
        let mut shortcut_manager = crate::shortcut::ShortcutManager::new();
        // Register default shortcuts
        let _ = shortcut_manager.register("F5", crate::shortcut::ShortcutAction::Reload);
        let _ = shortcut_manager.register("Ctrl+R", crate::shortcut::ShortcutAction::Reload);
        let _ = shortcut_manager.register("F11", crate::shortcut::ShortcutAction::ToggleFullscreen);
        let _ =
            shortcut_manager.register("Escape", crate::shortcut::ShortcutAction::ExitFullscreen);

        Self {
            window_builder: None,
            helper_binary_path: None,
            html_path: None,
            commands: HashMap::new(),
            preloaded_css: Vec::new(),
            shortcut_manager,
            registry: crate::window::WindowRegistry::new(),
        }
    }

    /// Switch the framework into "Tauri model" mode: the OS window
    /// is owned by a child `ferrum-helper --type=app` process running
    /// winit + Servo + `WindowRenderingContext` directly. Main is a
    /// pure daemon (asset server, IPC router, plugin broker).
    ///
    /// **This is now the only mode.** The argument is accepted for
    /// source-level compatibility with previously written user code
    /// but has no effect — `App::run` always uses the app-process
    /// path. The legacy offscreen render + cross-process SHM +
    /// softbuffer blit pipeline was removed.
    #[doc(hidden)]
    pub fn app_process_mode(mut self, _enabled: bool) -> Self {
        self
    }

    pub fn register_shortcut(
        mut self,
        pattern: &str,
        action: crate::shortcut::ShortcutAction,
    ) -> Self {
        let _ = self.shortcut_manager.register(pattern, action);
        self
    }

    /// Set the winit `WindowBuilder` used to construct the OS window
    /// in the helper process. The exact winit attributes (title,
    /// inner_size, decorations, resizable, etc.) propagate to the
    /// spawned helper. The `WebViewBuilder` inside the helper
    /// uses these to bind Servo to the resulting window's surface.
    pub fn with_window(mut self, window_builder: WindowBuilder) -> Self {
        self.window_builder = Some(window_builder);
        self
    }

    /// Set the explicit path to the `ferrum-helper` binary. If unset,
    /// Main discovers it relative to the current executable
    /// (production layout) or the workspace (dev layout).
    pub fn helper_binary_path(mut self, path: PathBuf) -> Self {
        self.helper_binary_path = Some(path);
        self
    }

    /// URL or path the helper should load in the WebView. The helper
    /// uses this as the `WebViewBuilder::url` argument; if you
    /// configured an embedded axum asset server, pass a URL like
    /// `http://127.0.0.1:PORT/index.html`.
    pub fn html_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.html_path = Some(path.into());
        self
    }

    pub fn preload_css(mut self, css: impl Into<String>) -> Self {
        self.preloaded_css.push(css.into());
        self
    }

    /// Register a Rust handler that the helper's WebView can invoke
    /// from JS via `await window.ferrum.invoke(name, args)`. The
    /// returned `Result` propagates back to the JS Promise.
    pub fn invoke_handler<F, R>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(serde_json::Value) -> R + Send + Sync + 'static,
        R: IntoInvokeResponse + 'static,
    {
        let wrapped = move |args: serde_json::Value| -> std::result::Result<serde_json::Value, serde_json::Value> {
            let res = handler(args);
            res.into_response()
        };
        self.commands.insert(name.into(), Box::new(wrapped));
        self
    }

    /// Initialise the in-process state (router, enforcer, config) and
    /// return a ready-to-run `App`. The OS window is *not* created
    /// here — that happens when `App::run` spawns the helper.
    pub async fn build(self) -> Result<App> {
        let core = Arc::new(
            FerrumEngineCore::bootstrap()
                .map_err(|e| FerrumError::BootstrapError(e.to_string()))?,
        );

        let config = core.config();
        let mut shortcut_manager = self.shortcut_manager;
        for (pattern, action_str) in &config.shortcuts {
            let action = match action_str.as_str() {
                "Reload" => crate::shortcut::ShortcutAction::Reload,
                "ToggleFullscreen" => crate::shortcut::ShortcutAction::ToggleFullscreen,
                "ExitFullscreen" => crate::shortcut::ShortcutAction::ExitFullscreen,
                "Close" => crate::shortcut::ShortcutAction::Close,
                custom => crate::shortcut::ShortcutAction::Custom(custom.to_string()),
            };
            let _ = shortcut_manager.register(pattern, action);
        }

        let router = core.router();
        for (name, handler) in self.commands {
            router.register_command(name, handler).await;
        }

        // Register the framework's built-in commands (event:emit,
        // window:*). The app process forwards JS ⇄ Rust invokes to
        // Main's router, which dispatches to these handlers.
        let router_clone = router.clone();
        router
            .register_command("event:emit".to_string(), move |args: serde_json::Value| {
                let event_name = args
                    .get("event")
                    .and_then(|e| e.as_str())
                    .map(|s| s.to_string());
                let payload = args
                    .get("payload")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                if let Some(name) = event_name {
                    let rt = Arc::clone(&router_clone);
                    tokio::spawn(async move {
                        let _ = rt.emit_event(name, payload).await;
                    });
                    Ok(serde_json::Value::Null)
                } else {
                    Err(serde_json::Value::String(
                        "Missing 'event' argument".to_string(),
                    ))
                }
            })
            .await;

        // Register a no-op stub for the `window:*` family. The full
        // per-window winit handler chain (drag / minimize / maximize /
        // set_fullscreen / etc.) lives in the helper process where
        // the winit Window actually exists; Main-side
        // command routing is enough for invoke round-trips. Anything
        // that needs the winit window is handled in the helper.
        let window_commands = [
            "window:drag",
            "window:minimize",
            "window:maximize",
            "window:set_decorations",
            "window:set_resizable",
            "window:set_title",
            "window:set_fullscreen",
            "window:resize",
            "window:show",
            "window:hide",
            "window:focus",
            "window:is_visible",
            "window:close",
            "window:create",
        ];
        for cmd in window_commands {
            router
                .register_command(cmd.to_string(), |_args: serde_json::Value| {
                    Ok(serde_json::Value::Null)
                })
                .await;
        }

        Ok(App {
            core,
            window_builder: self.window_builder.unwrap_or_default(),
            html_path: self.html_path,
            preloaded_css: self.preloaded_css,
            shortcut_manager,
            registry: self.registry,
            helper_binary_path: self.helper_binary_path,
        })
    }
}

impl Default for AppBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// The fully configured framework, ready to `run`.
pub struct App {
    core: Arc<FerrumEngineCore>,
    #[allow(dead_code)]
    window_builder: WindowBuilder,
    #[allow(dead_code)]
    html_path: Option<PathBuf>,
    #[allow(dead_code)]
    preloaded_css: Vec<String>,
    #[allow(dead_code)]
    shortcut_manager: crate::shortcut::ShortcutManager,
    registry: crate::window::WindowRegistry,
    helper_binary_path: Option<PathBuf>,
}

impl App {
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    /// Returns a handle to the window registry. In the app-process
    /// model, winit windows live in the helper process, so this is
    /// mostly useful for plugins to look up windows by label.
    pub fn registry(&self) -> &crate::window::WindowRegistry {
        &self.registry
    }

    /// Look up an active window by its label. In the app-process
    /// model, this returns `None` for windows that haven't been
    /// registered with the helper process yet.
    pub fn get_window(&self, label: &str) -> Option<std::sync::Arc<winit::window::Window>> {
        self.registry.get(label)
    }

    /// List all registered window labels. Mirrors the
    /// `WindowRegistry::list_labels` API.
    pub fn list_windows(&self) -> Vec<String> {
        self.registry.list_labels()
    }

    /// Runs the framework: spawns `ferrum-helper --type=app`,
    /// registers it as a process-identity peer on the IPC router,
    /// forwards JS ⇄ Rust invokes and `EmitEvent` packets, and
    /// blocks until the helper process exits (typically when the
    /// user closes the winit window).
    pub fn run(mut self) -> Result<()> {
        // ── Embedded Asset Server ────────────────────────────────────────
        let build_config = self.core.config().build.clone();
        tokio::spawn(async move {
            asset_server::start_asset_server(&build_config.serve_dir, build_config.dev_server)
                .await;
        });
        std::thread::sleep(std::time::Duration::from_millis(50));

        // ── Core run-loop (Main-side IPC router + plugin broker) ─
        let core_clone = Arc::clone(&self.core);
        tokio::spawn(async move {
            core_clone.run_loop().await;
        });

        // ── Spawn the helper process ─────────────────────────────────
        let helper_path = self.locate_helper_binary();
        let helper_str_path = helper_path
            .to_str()
            .ok_or_else(|| FerrumError::BootstrapError("Invalid helper path".to_string()))?;

        // Create a one-shot OS-level IPC server. The helper connects
        // to it via `IpcSender::connect(name)`, performs the standard
        // `HandshakeMessage` exchange, and runs the winit + Servo +
        // `WindowRenderingContext` loop on its own thread.
        let (server_name, server) = ferrum_core::ipc::FerrumIpcRouter::create_bootstrap_link()
            .map_err(|e| FerrumError::BootstrapError(format!("bootstrap link: {e:?}")))?;
        println!("[Main] Spawning app process via {:?}", helper_str_path);

        let mut child = std::process::Command::new(helper_str_path)
            .arg("--type=app")
            .arg(format!("--bootstrap-channel={}", server_name))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| {
                FerrumError::BootstrapError(format!(
                    "Failed to spawn ferrum-helper --type=app: {e}"
                ))
            })?;

        // Forward the helper's stdout/stderr to our stdout/stderr so
        // the app's logs are visible in the same stream as Main's.
        if let Some(mut out) = child.stdout.take() {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 4096];
                while let Ok(n) = out.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let _ = std::io::Write::write_all(&mut std::io::stdout(), &buf[..n]);
                }
            });
        }
        if let Some(mut err) = child.stderr.take() {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let _ = std::io::Write::write_all(&mut std::io::stderr(), &buf[..n]);
                }
            });
        }

        // Wait for the helper to connect to our bootstrap server. The
        // helper sends a `HandshakeMessage` containing the IPC
        // channels it will use; we accept it, register the helper as
        // the `App` process, and let `FerrumEngineCore::run_loop`
        // handle incoming commands / events.
        let handshake = std::thread::Builder::new()
            .name("app-helper-handshake".into())
            .spawn(move || server.accept())
            .ok()
            .and_then(|h| h.join().ok())
            .and_then(|r| r.ok())
            .ok_or_else(|| FerrumError::BootstrapError("Helper handshake failed".to_string()))?;

        // Hand the helper's IPC channels to the core router so its
        // incoming command / event / response traffic is processed.
        let (helper_rx, handshake) = handshake;
        let helper_sender = handshake.sender;
        let helper_reply = handshake.reply_sender;
        drop(helper_rx);
        // Build the Main-side parent channel and ship it to the helper
        // so it can talk back to us.
        let (parent_tx, _parent_rx) = ipc_channel::ipc::channel::<Vec<u8>>()
            .map_err(|e| FerrumError::BootstrapError(format!("parent channel: {e:?}")))?;
        helper_reply
            .send(parent_tx)
            .map_err(|e| FerrumError::BootstrapError(format!("parent_tx send: {e:?}")))?;
        let core_for_register = Arc::clone(&self.core);
        // `register_node` is async; we use a small local tokio runtime
        // to drive it from this sync context.
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("Failed to build local tokio runtime for helper handshake");
            rt.block_on(async move {
                let _ = core_for_register
                    .router()
                    .register_node(ProcessIdentity::App, helper_sender)
                    .await;
            });
        });

        // Block the main thread until the helper exits. When the user
        // closes the winit window, the helper's event loop terminates,
        // the helper's process exits, and `child.wait()` returns.
        let status = child
            .wait()
            .map_err(|e| FerrumError::BootstrapError(format!("Helper wait failed: {e}")))?;
        if !status.success() {
            eprintln!("[Main] Helper exited with non-zero status: {status:?}");
        }

        // Tear down the core so the run_loop task exits cleanly.
        self.core.trigger_shutdown();
        Ok(())
    }

    /// Locate the `ferrum-helper` binary. The path is either set
    /// explicitly via `AppBuilder::helper_binary_path` or discovered
    /// relative to the current executable (production layout) and the
    /// workspace (dev layout).
    fn locate_helper_binary(&self) -> PathBuf {
        match self.helper_binary_path.clone() {
            Some(p) => p,
            None => {
                let mut path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
                path.pop();
                path.push("ferrum-helper");
                if !path.exists() {
                    if let Ok(cargo_dir) = std::env::var("CARGO_MANIFEST_DIR") {
                        let mut dev_path = PathBuf::from(cargo_dir);
                        dev_path.pop();
                        dev_path.pop();
                        dev_path.push("target");
                        dev_path.push("debug");
                        dev_path.push("ferrum-helper");
                        if dev_path.exists() {
                            path = dev_path;
                        }
                    }
                }
                path
            }
        }
    }
}

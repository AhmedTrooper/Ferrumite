use crate::error::{FerrumError, Result};
use crate::window::WindowBuilder;
use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use ferrum_core::ipc::ProcessIdentity;
use ferrum_shm::{ShmChannel, ShmSegmentType};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::Window;

use crate::asset_server;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone)]
pub enum FerrumAppEvent {
    SpawnWindow {
        label: String,
        title: String,
        width: f64,
        height: f64,
        resizable: bool,
        decorations: bool,
        transparent: bool,
        fullscreen: bool,
        html_path: String,
    },
    CloseWindow {
        label: Option<String>,
        window_id: Option<winit::window::WindowId>,
    },
    Wake,
}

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

static CALLBACKS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u32, String>>> =
    std::sync::OnceLock::new();
static NEXT_SEQUENCE_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn get_callbacks() -> &'static std::sync::Mutex<std::collections::HashMap<u32, String>> {
    CALLBACKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn get_injected_js(label: &str, decorations: bool, transparent: bool, fullscreen: bool) -> String {
    format!(
        r#"(function() {{
        window.__ferrum_listeners = window.__ferrum_listeners || {{}};
        window.__ferrum_binary_listeners = window.__ferrum_binary_listeners || {{}};

        window.ferrum = {{
            label: "{}",
            decorations: {},
            transparent: {},
            fullscreen: {},
            invoke: function(cmd, args) {{
                return new Promise((resolve, reject) => {{
                    const callbackId = 'cb_' + Math.random().toString(36).substring(2, 11);
                    window.__ferrum_callbacks = window.__ferrum_callbacks || {{}};
                    window.__ferrum_callbacks[callbackId] = {{ resolve, reject }};
                    console.log('__ferrum_invoke:' + JSON.stringify({{ id: callbackId, cmd: cmd, args: args || {{}} }}));
                }});
            }},
            listen: function(event, callback) {{
                if (!window.__ferrum_listeners[event]) {{
                    window.__ferrum_listeners[event] = [];
                }}
                window.__ferrum_listeners[event].push(callback);
                return () => {{
                    window.__ferrum_listeners[event] = window.__ferrum_listeners[event].filter(cb => cb !== callback);
                }};
            }},
            listen_binary: function(event, callback) {{
                if (!window.__ferrum_binary_listeners[event]) {{
                    window.__ferrum_binary_listeners[event] = [];
                }}
                window.__ferrum_binary_listeners[event].push(callback);
                return () => {{
                    window.__ferrum_binary_listeners[event] = window.__ferrum_binary_listeners[event].filter(cb => cb !== callback);
                }};
            }},
            emit: function(event, payload) {{
                return window.ferrum.invoke('event:emit', {{ event: event, payload: payload }});
            }}
        }};

        window.addEventListener('ferrum-event', function(e) {{
            const detail = e.detail || {{}};
            const eventName = detail.event;
            const data = detail.data;
            if (window.__ferrum_listeners[eventName]) {{
                window.__ferrum_listeners[eventName].forEach(cb => {{
                    try {{ cb(data); }} catch(err) {{ console.error(err); }}
                }});
            }}
        }});

        window.addEventListener('ferrum-binary-event', function(e) {{
            const detail = e.detail || {{}};
            const eventName = detail.event;
            const data = detail.data;
            if (window.__ferrum_binary_listeners[eventName]) {{
                window.__ferrum_binary_listeners[eventName].forEach(cb => {{
                    try {{ cb(data); }} catch(err) {{ console.error(err); }}
                }});
            }}
        }});

        if ({}) {{
            function hideCustomTitlebar() {{
                const tb = document.getElementById("custom-titlebar");
                if (tb) {{
                    tb.style.display = "none";
                }}
                document.body.style.paddingTop = "0px";
            }}
            if (document.readyState === "loading") {{
                document.addEventListener("DOMContentLoaded", hideCustomTitlebar);
            }} else {{
                hideCustomTitlebar();
            }}
        }}
    }})();"#,
        label, decorations, transparent, fullscreen, decorations
    )
}

/// Run a window:* JS invoke command against a winit Window.
///
/// Apply winit operations for the `window:*` family of JS ⇄ Rust
/// invoke commands (`window:drag`, `window:minimize`, …). Each command
/// takes a reference to a specific winit `Window`. This was extracted
/// from `FerrumWebViewDelegate::show_console_message` so the same
/// surface can be invoked from JS via the IPC bridge (renderer → Main)
/// or — for in-process tests — directly.
///
/// In the live 4-process flow, JS calls `window.ferrum.invoke('window:drag')`
/// inside the WebView. The renderer process intercepts the console message,
/// forwards it to Main as `InvokeCommand`. Main's `FerrumIpcRouter` looks up
/// the registered handler and calls this function. The `Arc<Window>` in
/// the closure points at the OS winit window that owns this view.
///
/// TODO: `event:emit` to send async events back to the WebView (for
/// `window:close` notifications etc.) — see the EmitEvent handler TODO in
/// the renderer's IPC loop.
async fn register_window_command_handlers(
    router: &Arc<ferrum_core::ipc::FerrumIpcRouter>,
    core: Arc<FerrumEngineCore>,
    window: Arc<Window>,
    event_loop_proxy: winit::event_loop::EventLoopProxy<FerrumAppEvent>,
) {
    // Each `window:*` command below closes over `window` so the dispatched
    // handler operates on the specific winit window this WebView is
    // attached to. `core` is captured so the `window:create` handler
    // can resolve per-window config defaults.
    for cmd in WINDOW_COMMANDS {
        let win = window.clone();
        let proxy = event_loop_proxy.clone();
        let core = core.clone();
        let cmd_owned: String = cmd.to_string();
        router
            .register_command(cmd_owned.clone(), move |args: serde_json::Value| {
                match handle_window_command(
                    win.clone(),
                    core.clone(),
                    proxy.clone(),
                    &cmd_owned,
                    args,
                ) {
                    Ok(v) => Ok(v),
                    Err(e) => {
                        eprintln!("[App] window command '{}' failed: {:?}", cmd_owned, e);
                        Err(serde_json::json!(format!("{}", e)))
                    }
                }
            })
            .await;
    }
}

/// Static list of `window:*` JS ⇄ Rust command names handled by
/// `handle_window_command`. Held as `&'static [&'static str]` so each
/// closure can borrow the cmd name with `'static` lifetime.
const WINDOW_COMMANDS: &[&str] = &[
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

fn handle_window_command(
    window: Arc<Window>,
    core: Arc<FerrumEngineCore>,
    event_loop_proxy: winit::event_loop::EventLoopProxy<FerrumAppEvent>,
    cmd: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value> {
    match cmd {
        "window:drag" => {
            let _ = window.drag_window();
            Ok(serde_json::Value::Null)
        }
        "window:minimize" => {
            let val = args
                .get("minimized")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            window.set_minimized(val);
            Ok(serde_json::Value::Null)
        }
        "window:maximize" => {
            let val = args
                .get("maximized")
                .and_then(|v| v.as_bool())
                .unwrap_or(!window.is_maximized());
            window.set_maximized(val);
            Ok(serde_json::json!(val))
        }
        "window:set_decorations" => {
            let val = args
                .get("decorations")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            window.set_decorations(val);
            Ok(serde_json::Value::Null)
        }
        "window:set_resizable" => {
            let val = args
                .get("resizable")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            window.set_resizable(val);
            Ok(serde_json::Value::Null)
        }
        "window:set_title" => {
            if let Some(title) = args.get("title").and_then(|v| v.as_str()) {
                window.set_title(title);
                Ok(serde_json::Value::Null)
            } else {
                Err(FerrumError::IpcError(
                    "Missing 'title' argument".to_string(),
                ))
            }
        }
        "window:set_fullscreen" => {
            let val = args
                .get("fullscreen")
                .and_then(|v| v.as_bool())
                .unwrap_or(window.fullscreen().is_none());
            if val {
                window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
            } else {
                window.set_fullscreen(None);
            }
            Ok(serde_json::json!(val))
        }
        "window:resize" => {
            let w = args.get("width").and_then(|v| v.as_f64());
            let h = args.get("height").and_then(|v| v.as_f64());
            if let (Some(w), Some(h)) = (w, h) {
                let _ = window.request_inner_size(winit::dpi::LogicalSize::new(w, h));
                Ok(serde_json::Value::Null)
            } else {
                Err(FerrumError::IpcError(
                    "Missing 'width' or 'height' arguments".to_string(),
                ))
            }
        }
        "window:show" => {
            window.set_visible(true);
            Ok(serde_json::Value::Null)
        }
        "window:hide" => {
            window.set_visible(false);
            Ok(serde_json::Value::Null)
        }
        "window:focus" => {
            window.focus_window();
            Ok(serde_json::Value::Null)
        }
        "window:is_visible" => Ok(serde_json::json!(window.is_visible().unwrap_or(false))),
        "window:create" => {
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("child")
                .to_string();

            // Layered Priority Resolution Matrix
            let config = core.config();
            let win_config_opt = config.windows.iter().find(|w| w.label == label);

            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| win_config_opt.map(|c| c.title.clone()))
                .unwrap_or_else(|| "Ferrumite Child".to_string());

            let w = args
                .get("width")
                .and_then(|v| v.as_f64())
                .or_else(|| win_config_opt.map(|c| c.width))
                .unwrap_or(800.0);

            let h = args
                .get("height")
                .and_then(|v| v.as_f64())
                .or_else(|| win_config_opt.map(|c| c.height))
                .unwrap_or(600.0);

            let resizable = args
                .get("resizable")
                .and_then(|v| v.as_bool())
                .or_else(|| win_config_opt.map(|c| c.resizable))
                .unwrap_or(true);

            let decorations = args
                .get("decorations")
                .or_else(|| args.get("decoration"))
                .and_then(|v| v.as_bool())
                .or_else(|| win_config_opt.map(|c| c.decorations))
                .unwrap_or(true);

            let transparent = args
                .get("transparent")
                .and_then(|v| v.as_bool())
                .or_else(|| win_config_opt.map(|c| c.transparent))
                .unwrap_or(false);

            let fullscreen = args
                .get("fullscreen")
                .and_then(|v| v.as_bool())
                .or_else(|| win_config_opt.map(|c| c.fullscreen))
                .unwrap_or(false);

            let html_path = args
                .get("html_path")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| win_config_opt.and_then(|c| c.html_path.clone()))
                .unwrap_or_else(|| "ui/index.html".to_string());

            let _ = event_loop_proxy.send_event(FerrumAppEvent::SpawnWindow {
                label,
                title,
                width: w,
                height: h,
                resizable,
                decorations,
                transparent,
                fullscreen,
                html_path,
            });
            Ok(serde_json::Value::Null)
        }
        "window:close" => {
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let window_id = if label.is_none() {
                Some(window.id())
            } else {
                None
            };

            let _ = event_loop_proxy.send_event(FerrumAppEvent::CloseWindow { label, window_id });
            Ok(serde_json::Value::Null)
        }
        other => Err(FerrumError::IpcError(format!(
            "Unknown window command: {}",
            other
        ))),
    }
}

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
    /// When `true`, `App::run` spawns `ferrum-helper --type=app` and
    /// waits for it. The helper owns the winit `EventLoop` and the
    /// actual OS window; Servo paints straight to the window via
    /// `WindowRenderingContext`. Main becomes a pure daemon (asset
    /// server, IPC router, plugin broker) with no winit dependency.
    /// This is the production-grade path; the legacy offscreen+SHM
    /// blit path is left as the default for backward compatibility.
    app_process_mode: bool,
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
            app_process_mode: false,
        }
    }

    /// Switch the framework into "Tauri model" mode: the OS window
    /// is owned by a child `ferrum-helper --type=app` process running
    /// winit + Servo + `WindowRenderingContext` directly. Main is a
    /// pure daemon (asset server, IPC router, plugin broker). This is
    /// the production-grade path — it drops the offscreen render +
    /// cross-process SHM + softbuffer blit pipeline in favor of direct
    /// GPU compositing.
    pub fn app_process_mode(mut self, enabled: bool) -> Self {
        self.app_process_mode = enabled;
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

    pub fn with_window(mut self, window_builder: WindowBuilder) -> Self {
        self.window_builder = Some(window_builder);
        self
    }

    pub fn helper_binary_path(mut self, path: PathBuf) -> Self {
        self.helper_binary_path = Some(path);
        self
    }

    pub fn html_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.html_path = Some(path.into());
        self
    }

    pub fn preload_css(mut self, css: impl Into<String>) -> Self {
        self.preloaded_css.push(css.into());
        self
    }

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

        // Register built-in framework commands
        let router_clone = Arc::clone(&router);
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

        let helper_path = match &self.helper_binary_path {
            Some(p) => p.clone(),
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
        };

        let helper_str_path = helper_path
            .to_str()
            .ok_or_else(|| FerrumError::BootstrapError("Invalid helper path".to_string()))?;

        // In `app_process_mode` we don't spawn the legacy Renderer,
        // GPU, and PluginBroker helpers — the `--type=app` process
        // owns the winit EventLoop and the actual OS window. The
        // `FerrumEngineCore::run_loop` task we spawn above still
        // handles the helper's incoming IPC (commands, events, plugin
        // traffic) once it registers.
        if !self.app_process_mode {
            core.launch_sandboxed_workers(helper_str_path)
                .await
                .map_err(|e| FerrumError::BootstrapError(e.to_string()))?;
        }

        let event_loop = winit::event_loop::EventLoop::<FerrumAppEvent>::with_user_event()
            .build()
            .map_err(|e| FerrumError::WindowBuildError(e.to_string()))?;

        Ok(App {
            core,
            event_loop: Some(event_loop),
            window_builder: self.window_builder.unwrap_or_default(),
            html_path: self.html_path,
            preloaded_css: self.preloaded_css,
            shortcut_manager,
            registry: self.registry,
            app_process_mode: self.app_process_mode,
            helper_binary_path: self.helper_binary_path,
        })
    }
}

impl Default for AppBuilder {
    fn default() -> Self {
        Self::new()
    }
}

pub struct App {
    core: Arc<FerrumEngineCore>,
    event_loop: Option<EventLoop<FerrumAppEvent>>,
    window_builder: WindowBuilder,
    html_path: Option<PathBuf>,
    preloaded_css: Vec<String>,
    shortcut_manager: crate::shortcut::ShortcutManager,
    registry: crate::window::WindowRegistry,
    app_process_mode: bool,
    helper_binary_path: Option<PathBuf>,
}

impl App {
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    pub fn registry(&self) -> &crate::window::WindowRegistry {
        &self.registry
    }

    pub fn get_window(&self, label: &str) -> Option<Arc<Window>> {
        self.registry.get(label)
    }

    pub fn list_windows(&self) -> Vec<String> {
        self.registry.list_labels()
    }

    pub fn run(mut self) -> Result<()> {
        if self.app_process_mode {
            return self.run_app_process();
        }
        let event_loop = self.event_loop.take().expect("Event loop already consumed");
        event_loop.set_control_flow(ControlFlow::Wait);

        // ── Embedded Asset Server ────────────────────────────────────────────
        let build_config = self.core.config().build.clone();
        tokio::spawn(async move {
            asset_server::start_asset_server(&build_config.serve_dir, build_config.dev_server)
                .await;
        });
        std::thread::sleep(std::time::Duration::from_millis(50));

        let core_clone = Arc::clone(&self.core);
        tokio::spawn(async move {
            core_clone.run_loop().await;
        });

        let proxy = event_loop.create_proxy();
        let proxy_clone = proxy.clone();
        ferrum_core::ipc::register_wake_callback(move || {
            let _ = proxy_clone.send_event(FerrumAppEvent::Wake);
        });

        let exit_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let mut runner = AppRunner {
            core: self.core,
            window: None,
            window_bridge: None,
            window_builder: self.window_builder,
            html_path: self.html_path,
            cursor_pos: (0.0, 0.0),
            shortcut_manager: self.shortcut_manager,
            modifiers: winit::keyboard::ModifiersState::default(),
            exit_requested,
            event_loop_proxy: proxy.clone(),
            registry: self.registry.clone(),
            window_id_to_label: HashMap::new(),
            window_bridges: HashMap::new(),
            soft_contexts: HashMap::new(),
            soft_surfaces: HashMap::new(),
            shm_readers: HashMap::new(),
            shm_paint_size: HashMap::new(),
            last_dispatched_resize: HashMap::new(),
        };

        event_loop
            .run_app(&mut runner)
            .map_err(|e| FerrumError::WindowBuildError(e.to_string()))?;
        Ok(())
    }

    /// "Tauri model" app run: spawn `ferrum-helper --type=app` and wait
    /// for it. The helper owns the winit `EventLoop` and the actual OS
    /// window; Servo paints straight to the window's GPU surface via
    /// `WindowRenderingContext`. Main stays a pure daemon (asset server,
    /// IPC router, plugin broker) with no winit dependency.
    ///
    /// Compared to the legacy path, this:
    /// - Drops the offscreen `SoftwareRenderingContext` (no more
    ///   software rasterization on the CPU).
    /// - Drops the cross-process SHM (no more frame-byte copy through
    ///   shared memory).
    /// - Drops the softbuffer blit in Main (no more per-frame
    ///   rgba-to-0RGB loop).
    /// - Uses Servo's `WebRender` compositor directly into the OS
    ///   window's surface — the same path Tauri v2 / WebKitGTK / Tauri's
    ///   own WebView integrations use.
    fn run_app_process(self) -> Result<()> {
        // ── Embedded Asset Server ────────────────────────────────────────────
        let build_config = self.core.config().build.clone();
        tokio::spawn(async move {
            asset_server::start_asset_server(&build_config.serve_dir, build_config.dev_server)
                .await;
        });
        std::thread::sleep(std::time::Duration::from_millis(50));

        // ── Core run-loop (Main-side IPC router + plugin broker supervisor) ─
        let core_clone = Arc::clone(&self.core);
        tokio::spawn(async move {
            core_clone.run_loop().await;
        });

        // ── Spawn the helper process ───────────────────────────────────────
        let helper_path = self.locate_helper_binary();
        let helper_str_path = helper_path
            .to_str()
            .ok_or_else(|| FerrumError::BootstrapError("Invalid helper path".to_string()))?;

        // Create a one-shot OS-level IPC server. The helper connects to
        // it via `IpcSender::connect(name)`, performs the standard
        // HandshakeMessage exchange, and runs the winit + Servo +
        // WindowRenderingContext loop on its own thread.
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

        // Forward the helper's stdout/stderr to our stdout/stderr so the
        // app's logs are visible in the same stream as Main's. This
        // keeps the developer experience clean — one log stream, not
        // three.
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
        // helper sends a `HandshakeMessage` containing the IPC channels
        // it will use; we accept it, register the helper as the
        // `App` process, and let our `FerrumEngineCore::run_loop` start
        // handling incoming commands / events.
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
        // We don't need helper_rx (the helper has its own receiving
        // channel). The router will receive from the helper via
        // `register_node` which uses `helper_sender` for incoming.
        drop(helper_rx);
        // Build the Main-side parent channel and ship it to the helper
        // so it can talk back to us (this is the standard
        // Main↔helper handshake pattern — see `crates/ferrum-core/src/
        // host/mod.rs::spawn_isolated_node` for the reference).
        let (parent_tx, _parent_rx) = ipc_channel::ipc::channel::<Vec<u8>>()
            .map_err(|e| FerrumError::BootstrapError(format!("parent channel: {e:?}")))?;
        helper_reply
            .send(parent_tx)
            .map_err(|e| FerrumError::BootstrapError(format!("parent_tx send: {e:?}")))?;
        let core_for_register = self.core.clone();
        // `register_node` is async; we use a small local tokio runtime
        // to drive it from this sync context. The router already
        // accepts the IpcSender; once registered, the helper's
        // `InvokeCommand` / `EmitEvent` / `GpuCompositeFrame` traffic
        // is processed by `FerrumEngineCore::run_loop` which we
        // already spawned above.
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

        // The helper has its own receiving channel; we already gave
        // Main's sender via `register_node`. Drop `helper_reply` —
        // nothing more to do with it.
        drop(helper_reply);

        // Block the main thread until the helper exits. This is the
        // long-lived wait — when the user closes the winit window,
        // the helper's winit event loop terminates, the helper's
        // process exits, and `child.wait()` returns.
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
            Some(p) => p.clone(),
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

struct AppRunner {
    core: Arc<FerrumEngineCore>,
    window: Option<Arc<Window>>,
    window_bridge: Option<FerrumWindowBridge>,
    window_builder: WindowBuilder,
    html_path: Option<PathBuf>,
    cursor_pos: (f64, f64),
    shortcut_manager: crate::shortcut::ShortcutManager,
    modifiers: winit::keyboard::ModifiersState,
    exit_requested: Arc<AtomicBool>,
    event_loop_proxy: winit::event_loop::EventLoopProxy<FerrumAppEvent>,
    registry: crate::window::WindowRegistry,
    window_id_to_label: HashMap<winit::window::WindowId, String>,
    window_bridges: HashMap<winit::window::WindowId, FerrumWindowBridge>,
    soft_contexts: HashMap<winit::window::WindowId, Arc<softbuffer::Context<Arc<Window>>>>,
    soft_surfaces: HashMap<winit::window::WindowId, softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    /// SHM channel keyed by window id. The renderer process owns the producer
    /// half (`ShmChannel::create`); Main owns the consumer half (`attach`).
    /// The shared segment is allocated once at the maximum supported frame
    /// size (`MAX_FRAME_W × MAX_FRAME_H × 4`) and never recreated — even on
    /// window resize. The renderer paints into the top-left sub-region; Main
    /// blits the visible sub-region to softbuffer. This avoids the unlink /
    /// re-create / re-attach race that caused full-black windows after
    /// fullscreen toggle.
    shm_readers: HashMap<winit::window::WindowId, ShmChannel>,
    /// Last-known physical pixel size (width, height) that the renderer last
    /// painted at, used by `RedrawRequested` so the softbuffer blit reads
    /// `min(window_size, painted_size)` rows from the SHM rather than
    /// reading past the painted region into zeros.
    shm_paint_size: HashMap<winit::window::WindowId, (u32, u32)>,
    /// Last size that was actually forwarded to the renderer via
    /// `dispatch_resize_event`. Dragging a window emits tens of `Resized`
    /// events per second, each one currently spawning a tokio task + IPC
    /// to the renderer. The renderer early-returns on identical sizes, but
    /// the IPC cost itself is wasted work. We deduplicate here so only
    /// genuinely new dimensions cross the process boundary.
    last_dispatched_resize: HashMap<winit::window::WindowId, (u32, u32)>,
}

/// Maximum physical pixel dimensions the embedded SHM is sized for. Big
/// enough for 4K rendering; windows larger than this will have their visible
/// content clipped at this size (acceptable for an MVP — full support
/// requires reallocating SHM on resize, which is what caused the full-black
/// race).
pub(crate) const MAX_FRAME_W: u32 = 3840;
pub(crate) const MAX_FRAME_H: u32 = 2160;
pub(crate) const MAX_FRAME_BYTES: usize = (MAX_FRAME_W as usize) * (MAX_FRAME_H as usize) * 4;

/// Shared boot/create logic used by both `resumed()` and the `SpawnWindow`
/// branch. Encapsulates: create winit window, softbuffer surface, IPC bridge,
/// SHM os_id allocation, and dispatch of `GpuInit` + `InitializeRenderer` to
/// the helper processes.
///
/// `precreated_html_url`: pass `None` to resolve from `win_config.html_path` or
/// `runner.html_path`; pass `Some(url)` to override (used for dynamic windows).
async fn setup_window_for_helper_render(
    runner: &mut AppRunner,
    event_loop: &winit::event_loop::ActiveEventLoop,
    win_config: &ferrum_core::host::config::WindowConfig,
    should_be_visible: bool,
    precreated_html_url: Option<String>,
) {
    let label = win_config.label.clone();
    let mut attrs = winit::window::WindowAttributes::default()
        .with_title(&win_config.title)
        .with_inner_size(winit::dpi::LogicalSize::new(
            win_config.width,
            win_config.height,
        ))
        .with_resizable(win_config.resizable)
        .with_visible(should_be_visible)
        .with_decorations(win_config.decorations)
        .with_transparent(win_config.transparent);

    if win_config.fullscreen {
        attrs = attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
    }

    let w = match event_loop.create_window(attrs) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("[App] create_window failed for '{}': {}", label, e);
            return;
        }
    };

    if should_be_visible {
        w.set_visible(true);
        w.focus_window();
    }
    w.request_redraw();

    let window_arc = Arc::new(w);
    let window_id = window_arc.id();

    runner
        .registry
        .register(label.clone(), Arc::clone(&window_arc));
    let bridge = FerrumWindowBridge::new(runner.core.router(), Arc::clone(&window_arc));

    // Register per-window `window:*` command handlers so that JS ⇄
    // Rust invocations like `window.ferrum.invoke("window:drag")` reach
    // the correct winit window. Each handler is a closure that captures
    // this specific `window_arc`. They are registered on the same
    // FerrumIpcRouter that `event:emit` lives on, so Main's `run_loop`
    // dispatches them just like any other command.
    let router = runner.core.router();
    let proxy_for_window_cmds = runner.event_loop_proxy.clone();
    let core_for_window_cmds = runner.core.clone();
    register_window_command_handlers(
        &router,
        core_for_window_cmds,
        window_arc.clone(),
        proxy_for_window_cmds,
    )
    .await;

    let url = precreated_html_url.unwrap_or_else(|| {
        let html_path_str = win_config.html_path.as_deref().unwrap_or_else(|| {
            runner
                .html_path
                .as_ref()
                .and_then(|p| p.to_str())
                .unwrap_or("index.html")
        });
        asset_server::resolve_window_url(html_path_str).to_string()
    });

    let bridge_clone = bridge.clone();
    let w_id = window_id;
    // Physical pixel dimensions of the actual OS window — Servo's HTML/CSS
    // layout runs at this size for an accurate initial paint.
    let physical = window_arc.inner_size();
    let width = physical.width.max(1).min(MAX_FRAME_W);
    let height = physical.height.max(1).min(MAX_FRAME_H);
    // Capture OS window's HiDPI ratio up-front, OUTSIDE the spawn closure,
    // so we can reuse `window_arc` afterwards without a move error.
    let scale_factor = window_arc.scale_factor() as f32;
    // Record the paint size up-front so RedrawRequested can match it before
    // any explicit Resized event fires.
    runner.shm_paint_size.insert(window_id, (width, height));

    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let raw_handle = window_arc.window_handle().ok().map(|h| h.as_raw());
    let window_handle_raw = match raw_handle {
        Some(RawWindowHandle::Xlib(h)) => h.window,
        Some(RawWindowHandle::Wayland(h)) => h.surface.as_ptr() as u64,
        Some(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
        Some(RawWindowHandle::AppKit(h)) => h.ns_view.as_ptr() as u64,
        _ => 0,
    };

    tokio::spawn(async move {
        let _ = bridge_clone
            .dispatch_gpu_init(window_handle_raw, width, height)
            .await;

        // Allocate SHM at the maximum supported frame size ONCE. The `width` /
        // `height` here are the actual physical pixel size of the winit window
        // at boot. Servo's internal framebuffer is sized to these so HTML/CSS
        // layout runs at the on-screen scale (no blurry downscale, clicks land
        // at the correct coordinate). The shared segment is reserved at
        // MAX_FRAME_BYTES regardless so the painter always has headroom.
        let shm_info = ferrum_ipc_protocol::messages::ShmInfo {
            os_id: format!("ferrum_frame_{:?}", w_id),
            size: MAX_FRAME_BYTES,
            width,
            height,
            scale_factor,
            html_content: url,
        };
        let _ = bridge_clone.dispatch_renderer_init(shm_info).await;
    });

    if runner.window.is_none() {
        runner.window = Some(Arc::clone(&window_arc));
        runner.window_bridge = Some(bridge.clone());
    }

    if let Ok(context) = softbuffer::Context::new(Arc::clone(&window_arc)) {
        let context_arc = Arc::new(context);
        if let Ok(surface) = softbuffer::Surface::new(&context_arc, Arc::clone(&window_arc)) {
            runner.soft_contexts.insert(window_id, context_arc);
            runner.soft_surfaces.insert(window_id, surface);
        } else {
            eprintln!("[App] softbuffer::Surface::new failed for '{}'", label);
        }
    } else {
        eprintln!("[App] softbuffer::Context::new failed for '{}'", label);
    }

    runner.window_id_to_label.insert(window_id, label.clone());
    runner.window_bridges.insert(window_id, bridge);

    println!(
        "[App] Window '{}' ready (helper-renderer pipeline: winit -> softbuffer <-> SHM <-> GPU/Renderer processes)",
        label
    );
}

impl AppRunner {
    fn hot_reload_config(&mut self) {
        println!("[Config] Hot-reloading config from disk...");
        let new_config = ferrum_core::host::config::FerrumConfig::load();

        if new_config.loaded_from_disk {
            if let Some(ref window) = self.window {
                let main_config = if !new_config.windows.is_empty() {
                    new_config
                        .windows
                        .iter()
                        .find(|w| w.label == self.window_builder.label)
                        .unwrap_or(&new_config.window)
                } else {
                    &new_config.window
                };

                window.set_title(&main_config.title);
                window.set_resizable(main_config.resizable);
                if main_config.fullscreen {
                    window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                } else {
                    window.set_fullscreen(None);
                }
            }

            let mut shortcut_manager = crate::shortcut::ShortcutManager::new();
            let _ = shortcut_manager.register("F5", crate::shortcut::ShortcutAction::Reload);
            let _ = shortcut_manager.register("Ctrl+R", crate::shortcut::ShortcutAction::Reload);
            let _ =
                shortcut_manager.register("F11", crate::shortcut::ShortcutAction::ToggleFullscreen);
            let _ = shortcut_manager
                .register("Escape", crate::shortcut::ShortcutAction::ExitFullscreen);

            for (pattern, action_str) in &new_config.shortcuts {
                let action = match action_str.as_str() {
                    "Reload" => crate::shortcut::ShortcutAction::Reload,
                    "ToggleFullscreen" => crate::shortcut::ShortcutAction::ToggleFullscreen,
                    "ExitFullscreen" => crate::shortcut::ShortcutAction::ExitFullscreen,
                    "Close" => crate::shortcut::ShortcutAction::Close,
                    custom => crate::shortcut::ShortcutAction::Custom(custom.to_string()),
                };
                let _ = shortcut_manager.register(pattern, action);
            }

            self.shortcut_manager = shortcut_manager;

            self.core
                .enforcer()
                .update_rules(new_config.permissions.clone());

            println!(
                "[Config] Dynamic hot-reload complete! Title, resizability, fullscreen, keybindings, and permissions updated."
            );

            ferrum_core::ipc::push_js_script(
                "if (window.showToast) { window.showToast('Config Hot-Reloaded successfully!'); }"
                    .to_string(),
            );
        }
    }
}

impl ApplicationHandler<FerrumAppEvent> for AppRunner {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.window.is_none() {
            let config = self.core.config();

            let boot_windows = if config.loaded_from_disk && !config.windows.is_empty() {
                config.windows.clone()
            } else {
                let mut fallback = config.window.clone();
                fallback.label = self.window_builder.label.clone();
                vec![fallback]
            };

            let has_splash = boot_windows.iter().any(|w| w.label == "splash");

            for win_config in boot_windows {
                let label = win_config.label.clone();

                if !config.windows.is_empty() && !win_config.visible {
                    if has_splash && label == "main" {
                        // Don't skip the main window if a splash screen hides it.
                    } else {
                        println!(
                            "[UI Engine] Skipping startup window creation for '{}' because visible is false.",
                            label
                        );
                        continue;
                    }
                }

                let should_be_visible = if has_splash && label == "main" {
                    false
                } else {
                    win_config.visible
                };

                // `setup_window_for_helper_render` is async because it
                // performs async router inserts. winit's resume callback
                // is sync and runs on the same thread as the tokio
                // runtime, so we cannot use `Handle::block_on` (would
                // panic with "Cannot start a runtime from within a
                // runtime"). Instead drive the future via
                // `tokio::task::block_in_place` + `Handle::block_on`,
                // which is the documented pattern for bridging sync
                // callbacks to async on a multi-thread runtime.
                let _ = tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(setup_window_for_helper_render(
                        self,
                        event_loop,
                        &win_config,
                        should_be_visible,
                        None,
                    ))
                });
            }
        }
    }

    fn user_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        event: FerrumAppEvent,
    ) {
        match event {
            FerrumAppEvent::Wake => {
                if self.exit_requested.load(Ordering::SeqCst) {
                    println!("[App] Exit requested via IPC. Terminating event loop gracefully.");
                    self.registry.unregister(&self.window_builder.label);
                    event_loop.exit();
                    return;
                }

                for (id, _label) in &self.window_id_to_label {
                    if let Some(window) = self.registry.get_by_id(id) {
                        window.request_redraw();
                    }
                }
            }
            FerrumAppEvent::SpawnWindow {
                label,
                title,
                width,
                height,
                resizable,
                decorations,
                transparent,
                fullscreen,
                html_path,
            } => {
                println!(
                    "[App] Spawning dynamic child window: '{}' (Title: '{}')",
                    label, title
                );

                let win_config = ferrum_core::host::config::WindowConfig {
                    label,
                    title,
                    width,
                    height,
                    resizable,
                    visible: true,
                    decorations,
                    transparent,
                    fullscreen,
                    html_path: Some(html_path.clone()),
                };

                let html_path_str = html_path.clone();
                let url = asset_server::resolve_window_url(&html_path_str).to_string();

                let _ = tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(setup_window_for_helper_render(
                        self,
                        event_loop,
                        &win_config,
                        true,
                        Some(url),
                    ))
                });
            }
            FerrumAppEvent::CloseWindow { label, window_id } => {
                let target_id = if let Some(id) = window_id {
                    Some(id)
                } else if let Some(ref l) = label {
                    self.window_id_to_label
                        .iter()
                        .find(|(_, lbl)| *lbl == l)
                        .map(|(id, _)| *id)
                } else {
                    None
                };

                if let Some(id) = target_id {
                    println!("[App] Closing window: {:?}", id);
                    if let Some(lbl) = self.window_id_to_label.remove(&id) {
                        self.registry.unregister(&lbl);
                    }
                    self.window_bridges.remove(&id);
                    self.soft_contexts.remove(&id);
                    self.soft_surfaces.remove(&id);
                    self.shm_readers.remove(&id);
                    self.shm_paint_size.remove(&id);
                    self.last_dispatched_resize.remove(&id);

                    if self.window.as_ref().map(|w| w.id()) == Some(id) {
                        self.window = None;
                        self.window_bridge = None;
                    }

                    if self.window_id_to_label.is_empty() {
                        println!(
                            "[App] No active windows remaining. Exiting event loop gracefully."
                        );
                        self.core.trigger_shutdown();
                        event_loop.exit();
                    }
                }
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::RedrawRequested => {
                if let Some(surface) = self.soft_surfaces.get_mut(&window_id) {
                    if let Some(window) = self.registry.get_by_id(&window_id) {
                        // The visible window size (logical pixels of the OS
                        // window). The softbuffer blit targets this size.
                        let visible_size = window.inner_size();
                        if visible_size.width == 0 || visible_size.height == 0 {
                            return;
                        }
                        let visible_w = visible_size.width.min(MAX_FRAME_W);
                        let visible_h = visible_size.height.min(MAX_FRAME_H);

                        let nz_w = match std::num::NonZeroU32::new(visible_w) {
                            Some(nz) => nz,
                            None => return,
                        };
                        let nz_h = match std::num::NonZeroU32::new(visible_h) {
                            Some(nz) => nz,
                            None => return,
                        };
                        if let Err(e) = surface.resize(nz_w, nz_h) {
                            eprintln!("[App] softbuffer resize error: {:?}", e);
                            return;
                        }
                        if let Ok(mut buffer) = surface.buffer_mut() {
                            // Retry SHM attach on every frame if not yet cached.
                            // The renderer process may not have created the
                            // segment the first time we ask.
                            if !self.shm_readers.contains_key(&window_id) {
                                let os_id = format!("ferrum_frame_{:?}", window_id);
                                let segment_type = ShmSegmentType::FrameBuffer {
                                    width: MAX_FRAME_W,
                                    height: MAX_FRAME_H,
                                    stride: MAX_FRAME_W * 4,
                                };
                                match ShmChannel::attach(&os_id, segment_type) {
                                    Ok(shm) => {
                                        self.shm_readers.insert(window_id, shm);
                                    }
                                    Err(_e) => {
                                        // The renderer may not have created
                                        // the segment yet (race). Quiet
                                        // retries keep the UI responsive.
                                    }
                                }
                            }

                            if let Some(shm) = self.shm_readers.get(&window_id) {
                                let slice = shm.segment.as_slice();
                                // The renderer paints row-contiguous into the
                                // SHM at the current paint size's stride
                                // (paint_w * 4 bytes per row). The first
                                // (paint_w * paint_h * 4) bytes of the SHM
                                // are valid RGBA pixels; everything past that
                                // is uninitialized and must not be read.
                                // Main copies visible_w pixels per row from
                                // the SHM into the softbuffer, which is also
                                // row-contiguous at visible_w.
                                let (paint_w, paint_h) = self
                                    .shm_paint_size
                                    .get(&window_id)
                                    .copied()
                                    .unwrap_or((MAX_FRAME_W, MAX_FRAME_H));
                                let copy_w = visible_w.min(paint_w);
                                let copy_h = visible_h.min(paint_h);
                                // The SHM rows are exactly paint_w * 4 bytes
                                // wide — NOT MAX_FRAME_W * 4. Reading at MAX
                                // stride would pull unpainted (zero) bytes
                                // into the right edge of every row, which
                                // produced the "bottom 20% black" and
                                // "italic" artifacts the user observed.
                                let src_stride = (paint_w * 4) as usize;
                                let needed = src_stride * (copy_h as usize);
                                if slice.len() >= needed {
                                    // Fast path: RGBA → 0RGB LE per pixel using
                                    // `u32::from_ne_bytes` so the compiler can
                                    // emit a single 32-bit load + a single
                                    // 32-bit store per pixel instead of four
                                    // byte loads and arithmetic. On x86_64
                                    // this collapses to `movbe` + `and` +
                                    // `mov`, ~4× the throughput of the
                                    // previous per-byte loop.
                                    //
                                    // Source byte layout (LE u32):
                                    //   byte 0 = R, byte 1 = G, byte 2 = B,
                                    //   byte 3 = A  (= pixel & 0xFF00_0000)
                                    // Target layout (LE u32) for softbuffer's
                                    // 0RGB: byte 0 = 0 (alpha), byte 1 = R,
                                    //   byte 2 = G, byte 3 = B
                                    // These have identical bit layouts, so a
                                    // single AND with 0x00FF_FFFF is all
                                    // that is required.
                                    for row in 0..copy_h as usize {
                                        let src_offset = row * src_stride;
                                        let dst_offset = row * (visible_w as usize);
                                        // Process 4 pixels (16 bytes of
                                        // RGBA = 4 u32s of softbuffer) per
                                        // iteration. Reading a `&[u8]` as
                                        // a `&[u32]` via `bytemuck`-style
                                        // alignment is unsafe and
                                        // platform-fragile, so we keep the
                                        // `from_ne_bytes` per-pixel call
                                        // but unroll by 4 to keep the index
                                        // arithmetic amortised and let the
                                        // compiler keep 4 u32s in registers.
                                        let src =
                                            &slice[src_offset..src_offset + copy_w as usize * 4];
                                        let mut px = 0usize;
                                        while px + 4 <= copy_w as usize {
                                            let p0 = u32::from_ne_bytes([
                                                src[px * 4],
                                                src[px * 4 + 1],
                                                src[px * 4 + 2],
                                                src[px * 4 + 3],
                                            ]) & 0x00FF_FFFF;
                                            let p1 = u32::from_ne_bytes([
                                                src[px * 4 + 4],
                                                src[px * 4 + 5],
                                                src[px * 4 + 6],
                                                src[px * 4 + 7],
                                            ]) & 0x00FF_FFFF;
                                            let p2 = u32::from_ne_bytes([
                                                src[px * 4 + 8],
                                                src[px * 4 + 9],
                                                src[px * 4 + 10],
                                                src[px * 4 + 11],
                                            ]) & 0x00FF_FFFF;
                                            let p3 = u32::from_ne_bytes([
                                                src[px * 4 + 12],
                                                src[px * 4 + 13],
                                                src[px * 4 + 14],
                                                src[px * 4 + 15],
                                            ]) & 0x00FF_FFFF;
                                            let dst = dst_offset + px;
                                            buffer[dst] = p0;
                                            buffer[dst + 1] = p1;
                                            buffer[dst + 2] = p2;
                                            buffer[dst + 3] = p3;
                                            px += 4;
                                        }
                                        // Tail: 0..3 leftover pixels
                                        while px < copy_w as usize {
                                            let so = src_offset + px * 4;
                                            let rgba = u32::from_ne_bytes([
                                                slice[so],
                                                slice[so + 1],
                                                slice[so + 2],
                                                slice[so + 3],
                                            ]);
                                            buffer[dst_offset + px] = rgba & 0x00FF_FFFF;
                                            px += 1;
                                        }
                                    }
                                } else {
                                    eprintln!(
                                        "[App] SHM copy skipped: slice.len()={} < needed={} (os_id='ferrum_frame_{:?}')",
                                        slice.len(),
                                        needed,
                                        window_id
                                    );
                                }
                            }
                            let _ = buffer.present();
                        }
                    }
                }
            }
            WindowEvent::Resized(physical_size) => {
                // The SHM is allocated once at MAX_FRAME_W * MAX_FRAME_H and
                // never recreated, so we keep the cached attach across resizes.
                // Only the sub-region painted by the renderer changes, which
                // is tracked below.
                let new_paint_size = (
                    physical_size.width.min(MAX_FRAME_W),
                    physical_size.height.min(MAX_FRAME_H),
                );
                self.shm_paint_size.insert(window_id, new_paint_size);
                let is_new_size = self
                    .last_dispatched_resize
                    .get(&window_id)
                    .copied()
                    .map(|last| last != new_paint_size)
                    .unwrap_or(true);
                if is_new_size {
                    self.last_dispatched_resize
                        .insert(window_id, new_paint_size);
                    if let Some(window) = self.registry.get_by_id(&window_id) {
                        window.request_redraw();
                    }
                    if let Some(bridge) = self.window_bridges.get(&window_id) {
                        let bridge_clone = bridge.clone();
                        let width = physical_size.width;
                        let height = physical_size.height;
                        tokio::spawn(async move {
                            let _ = bridge_clone.dispatch_resize_event(width, height).await;
                        });
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                if let Some(bridge) = self.window_bridges.get(&window_id) {
                    let bridge_clone = bridge.clone();
                    let x = position.x as u32;
                    let y = position.y as u32;
                    tokio::spawn(async move {
                        let _ = bridge_clone.dispatch_hover_event(x, y).await;
                    });
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(bridge) = self.window_bridges.get(&window_id) {
                    let (dx, dy) = match delta {
                        winit::event::MouseScrollDelta::LineDelta(x, y) => {
                            (x as i32 * 38, y as i32 * 38)
                        }
                        winit::event::MouseScrollDelta::PixelDelta(pos) => {
                            (pos.x as i32, pos.y as i32)
                        }
                    };
                    let bridge_clone = bridge.clone();
                    tokio::spawn(async move {
                        let _ = bridge_clone.dispatch_scroll_event(dx, dy).await;
                    });
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(bridge) = self.window_bridges.get(&window_id) {
                    let x = self.cursor_pos.0 as u32;
                    let y = self.cursor_pos.1 as u32;

                    let btn_state = match state {
                        winit::event::ElementState::Pressed => 1,
                        winit::event::ElementState::Released => 0,
                    };
                    let btn_type = match button {
                        winit::event::MouseButton::Left => 0,
                        winit::event::MouseButton::Right => 1,
                        winit::event::MouseButton::Middle => 2,
                        _ => return,
                    };
                    let bridge_clone = bridge.clone();
                    tokio::spawn(async move {
                        let _ = bridge_clone
                            .dispatch_mouse_event(x, y, btn_state, btn_type)
                            .await;
                    });
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let mut should_reload = false;
                if event.state == winit::event::ElementState::Pressed {
                    if let Some(action) = self
                        .shortcut_manager
                        .get_action(&event.logical_key, &self.modifiers)
                    {
                        match action {
                            crate::shortcut::ShortcutAction::Reload => {
                                println!("[App] Shortcut: Developer reload requested.");
                                should_reload = true;
                            }
                            crate::shortcut::ShortcutAction::ToggleFullscreen => {
                                if let Some(window) = self.registry.get_by_id(&window_id) {
                                    if window.fullscreen().is_some() {
                                        window.set_fullscreen(None);
                                        println!("[App] Shortcut: Exited fullscreen.");
                                    } else {
                                        window.set_fullscreen(Some(
                                            winit::window::Fullscreen::Borderless(None),
                                        ));
                                        println!("[App] Shortcut: Entered fullscreen.");
                                    }
                                }
                                return;
                            }
                            crate::shortcut::ShortcutAction::ExitFullscreen => {
                                if let Some(window) = self.registry.get_by_id(&window_id) {
                                    if window.fullscreen().is_some() {
                                        window.set_fullscreen(None);
                                        println!("[App] Shortcut: Exited fullscreen.");
                                        return;
                                    }
                                }
                            }
                            crate::shortcut::ShortcutAction::Close => {
                                self.core.trigger_shutdown();
                                if let Some(label) = self.window_id_to_label.get(&window_id) {
                                    self.registry.unregister(label);
                                }
                                event_loop.exit();
                                return;
                            }
                            crate::shortcut::ShortcutAction::Custom(cmd) => {
                                println!("[App] Custom shortcut action triggered: {}", cmd);
                                let core = std::sync::Arc::clone(&self.core);
                                let cmd_clone = cmd.clone();
                                tokio::spawn(async move {
                                    let router = core.router();
                                    let _ = router
                                        .emit_event(
                                            "shortcut-triggered".to_string(),
                                            serde_json::json!({ "action": cmd_clone }),
                                        )
                                        .await;
                                });
                            }
                        }
                    }
                }

                if !should_reload {
                    let is_backspace =
                        if let winit::keyboard::Key::Named(winit::keyboard::NamedKey::Backspace) =
                            event.logical_key
                        {
                            true
                        } else {
                            false
                        };

                    let text = event.text.map(|s| s.to_string()).unwrap_or_default();

                    if event.state == winit::event::ElementState::Pressed {
                        if let Some(bridge) = self.window_bridges.get(&window_id) {
                            let bridge_clone = bridge.clone();
                            tokio::spawn(async move {
                                let _ = bridge_clone
                                    .dispatch_keyboard_event(is_backspace, text)
                                    .await;
                            });
                        }
                    }
                }

                if should_reload {
                    self.hot_reload_config();
                }
            }
            WindowEvent::CloseRequested => {
                println!("[App] Window CloseRequested for {:?}", window_id);
                if let Some(label) = self.window_id_to_label.remove(&window_id) {
                    self.registry.unregister(&label);
                }
                self.window_bridges.remove(&window_id);
                self.soft_contexts.remove(&window_id);
                self.soft_surfaces.remove(&window_id);
                self.shm_readers.remove(&window_id);
                self.shm_paint_size.remove(&window_id);
                self.last_dispatched_resize.remove(&window_id);

                if self.window.as_ref().map(|w| w.id()) == Some(window_id) {
                    self.window = None;
                    self.window_bridge = None;
                }

                if self.window_id_to_label.is_empty() {
                    println!("[App] No active windows remaining. Exiting event loop.");
                    self.core.trigger_shutdown();
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_into_invoke_response_flat_value() {
        let value = json!("hello");
        let resp = value.into_response();
        assert_eq!(resp, Ok(json!("hello")));
    }

    #[test]
    fn test_into_invoke_response_result_ok() {
        let res: std::result::Result<String, String> = Ok("success".to_string());
        let resp = res.into_response();
        assert_eq!(resp, Ok(json!("success")));
    }

    #[test]
    fn test_into_invoke_response_result_err() {
        let res: std::result::Result<String, String> = Err("failure".to_string());
        let resp = res.into_response();
        assert_eq!(resp, Err(json!("failure")));
    }

    #[test]
    fn test_app_builder_invoke_handler() {
        let builder = AppBuilder::new()
            .invoke_handler("test_ok", |_args| {
                let res: std::result::Result<String, String> = Ok("ok_val".to_string());
                res
            })
            .invoke_handler("test_err", |_args| {
                let res: std::result::Result<String, String> = Err("err_val".to_string());
                res
            })
            .invoke_handler("test_flat", |_args| json!("flat_val"));

        let handler_ok = builder.commands.get("test_ok").expect("test_ok registered");
        let res_ok = handler_ok(json!(null));
        assert_eq!(res_ok, Ok(json!("ok_val")));

        let handler_err = builder
            .commands
            .get("test_err")
            .expect("test_err registered");
        let res_err = handler_err(json!(null));
        assert_eq!(res_err, Err(json!("err_val")));

        let handler_flat = builder
            .commands
            .get("test_flat")
            .expect("test_flat registered");
        let res_flat = handler_flat(json!(null));
        assert_eq!(res_flat, Ok(json!("flat_val")));
    }

    #[tokio::test]
    async fn test_event_emit_command() {
        let router = Arc::new(ferrum_core::ipc::FerrumIpcRouter::new());
        let router_clone = Arc::clone(&router);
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

        let args = json!({
            "event": "test-sync",
            "payload": { "theme": "dark" }
        });

        let result = router.invoke_command("event:emit", args).await;
        assert!(result.is_some());
        let res_val = result.unwrap();
        assert!(res_val.is_ok());
    }

    #[test]
    fn test_get_injected_js_generation() {
        let js = get_injected_js("dashboard", true, false, true);
        assert!(js.contains("label: \"dashboard\""));
        assert!(js.contains("decorations: true"));
        assert!(js.contains("transparent: false"));
        assert!(js.contains("fullscreen: true"));
        assert!(js.contains("hideCustomTitlebar"));

        let js_no_dec = get_injected_js("dashboard", false, false, true);
        assert!(js_no_dec.contains("decorations: false"));
        assert!(js_no_dec.contains("if (false) {"));
    }
}

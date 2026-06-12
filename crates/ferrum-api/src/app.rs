use crate::error::{FerrumError, Result};
use crate::window::WindowBuilder;
use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::rc::Rc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::Window;

use servo::{
    DevicePoint, EventLoopWaker, InputEvent, Key, KeyState, KeyboardEvent,
    MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent,
    Servo, ServoBuilder, WebView, WebViewBuilder, WebViewDelegate,
    WebViewPoint, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
    RenderingContext, ConsoleLogLevel, UserContentManager, UserScript,
};
use euclid::Scale;
use url::Url;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use std::sync::atomic::{AtomicBool, Ordering};
use crate::asset_server;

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

static CALLBACKS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u32, String>>> = std::sync::OnceLock::new();
static NEXT_SEQUENCE_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn get_callbacks() -> &'static std::sync::Mutex<std::collections::HashMap<u32, String>> {
    CALLBACKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn get_injected_js(
    label: &str,
    decorations: bool,
    transparent: bool,
    fullscreen: bool,
) -> String {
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

struct FerrumWebViewDelegate {
    label: String,
    window: Arc<Window>,
    frame_ready: Arc<AtomicBool>,
    core: Arc<ferrum_core::FerrumEngineCore>,
    event_loop_proxy: winit::event_loop::EventLoopProxy<FerrumAppEvent>,
    visible: bool,
}

impl WebViewDelegate for FerrumWebViewDelegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.frame_ready.store(true, Ordering::Release);
        self.window.request_redraw();

        // Automatically reveal the window on first frame to prevent white-flash stutters
        if self.visible && !self.window.is_visible().unwrap_or(true) {
            self.window.set_visible(true);
            self.window.focus_window();
            println!("[UI Engine] First frame ready. Automatically revealing window to prevent white flash.");
            
            // Zero-boilerplate Splash Screen auto-closer:
            // Whenever the window named "main" is revealed, automatically close the "splash" window!
            if self.label == "main" {
                println!("[UI Engine] Main window revealed. Automatically tearing down splash screen window...");
                let _ = self.event_loop_proxy.send_event(FerrumAppEvent::CloseWindow {
                    label: Some("splash".to_string()),
                    window_id: None,
                });
            }
        }
    }

    fn show_console_message(&self, _: WebView, level: ConsoleLogLevel, message: String) {
        if message.starts_with("__ferrum_invoke:") {
            let json_str = &message["__ferrum_invoke:".len()..];
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
                if let (Some(id), Some(cmd), Some(args)) = (
                    val.get("id").and_then(|v| v.as_str()),
                    val.get("cmd").and_then(|v| v.as_str()),
                    val.get("args"),
                ) {
                    let id = id.to_string();
                    let cmd = cmd.to_string();
                    let args = args.clone();
                    
                    if cmd.starts_with("window:") {
                        let enforcer = self.core.enforcer();
                        let window = Arc::clone(&self.window);
                        let event_loop_proxy = self.event_loop_proxy.clone();
                        let core = Arc::clone(&self.core);
                        
                        let has_perm = enforcer.verify_generic_permission(&cmd);
                        
                        tokio::spawn(async move {
                            if !has_perm {
                                let error_msg = format!("Permission denied: command '{}' is not authorized in ferrum.config.json rules", cmd);
                                let error_str = serde_json::to_string(&error_msg).unwrap_or_else(|_| "null".to_string());
                                let callback_script = format!(
                                    "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                        window.__ferrum_callbacks['{}'].reject({}); \
                                        delete window.__ferrum_callbacks['{}']; \
                                    }}",
                                    id, id, error_str, id
                                );
                                ferrum_core::ipc::push_js_script(callback_script);
                                return;
                            }
                            
                            let result = match cmd.as_str() {
                                "window:drag" => {
                                    let _ = window.drag_window();
                                    Ok(serde_json::Value::Null)
                                }
                                "window:minimize" => {
                                    let val = args.get("minimized").and_then(|v| v.as_bool()).unwrap_or(true);
                                    window.set_minimized(val);
                                    Ok(serde_json::Value::Null)
                                }
                                "window:maximize" => {
                                    let val = args.get("maximized").and_then(|v| v.as_bool()).unwrap_or(!window.is_maximized());
                                    window.set_maximized(val);
                                    Ok(serde_json::json!(val))
                                }
                                "window:set_decorations" => {
                                    let val = args.get("decorations").and_then(|v| v.as_bool()).unwrap_or(true);
                                    window.set_decorations(val);
                                    Ok(serde_json::Value::Null)
                                }
                                "window:set_resizable" => {
                                    let val = args.get("resizable").and_then(|v| v.as_bool()).unwrap_or(true);
                                    window.set_resizable(val);
                                    Ok(serde_json::Value::Null)
                                }
                                "window:set_title" => {
                                    if let Some(title) = args.get("title").and_then(|v| v.as_str()) {
                                        window.set_title(title);
                                        Ok(serde_json::Value::Null)
                                    } else {
                                        Err("Missing 'title' argument".to_string())
                                    }
                                }
                                "window:set_fullscreen" => {
                                    let val = args.get("fullscreen").and_then(|v| v.as_bool()).unwrap_or(window.fullscreen().is_none());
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
                                        Err("Missing 'width' or 'height' arguments".to_string())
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
                                "window:is_visible" => {
                                    Ok(serde_json::json!(window.is_visible().unwrap_or(false)))
                                }
                                "window:create" => {
                                    let label = args.get("label").and_then(|v| v.as_str()).unwrap_or("child").to_string();
                                    
                                    // Layered Priority Resolution Matrix
                                    let config = core.config();
                                    let win_config_opt = config.windows.iter().find(|w| w.label == label);

                                    let title = args.get("title").and_then(|v| v.as_str()).map(|s| s.to_string())
                                        .or_else(|| win_config_opt.map(|c| c.title.clone()))
                                        .unwrap_or_else(|| "Ferrumite Child".to_string());
                                        
                                    let w = args.get("width").and_then(|v| v.as_f64())
                                        .or_else(|| win_config_opt.map(|c| c.width))
                                        .unwrap_or(800.0);
                                        
                                    let h = args.get("height").and_then(|v| v.as_f64())
                                        .or_else(|| win_config_opt.map(|c| c.height))
                                        .unwrap_or(600.0);
                                        
                                    let resizable = args.get("resizable").and_then(|v| v.as_bool())
                                        .or_else(|| win_config_opt.map(|c| c.resizable))
                                        .unwrap_or(true);
                                        
                                    let decorations = args.get("decorations").or_else(|| args.get("decoration")).and_then(|v| v.as_bool())
                                        .or_else(|| win_config_opt.map(|c| c.decorations))
                                        .unwrap_or(true);
                                        
                                    let transparent = args.get("transparent").and_then(|v| v.as_bool())
                                        .or_else(|| win_config_opt.map(|c| c.transparent))
                                        .unwrap_or(false);
                                        
                                    let fullscreen = args.get("fullscreen").and_then(|v| v.as_bool())
                                        .or_else(|| win_config_opt.map(|c| c.fullscreen))
                                        .unwrap_or(false);
                                        
                                    let html_path = args.get("html_path").and_then(|v| v.as_str()).map(|s| s.to_string())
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
                                    let label = args.get("label").and_then(|v| v.as_str()).map(|s| s.to_string());
                                    let window_id = if label.is_none() {
                                        Some(window.id())
                                    } else {
                                        None
                                    };

                                    let _ = event_loop_proxy.send_event(FerrumAppEvent::CloseWindow {
                                        label,
                                        window_id,
                                    });
                                    Ok(serde_json::Value::Null)
                                }
                                _ => Err(format!("Unknown window command: {}", cmd)),
                            };
                            
                            match result {
                                Ok(val) => {
                                    let response_str = serde_json::to_string(&val).unwrap_or_else(|_| "null".to_string());
                                    let callback_script = format!(
                                        "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                            window.__ferrum_callbacks['{}'].resolve({}); \
                                            delete window.__ferrum_callbacks['{}']; \
                                        }}",
                                        id, id, response_str, id
                                    );
                                    ferrum_core::ipc::push_js_script(callback_script);
                                }
                                Err(err_msg) => {
                                    let error_str = serde_json::to_string(&err_msg).unwrap_or_else(|_| "null".to_string());
                                    let callback_script = format!(
                                        "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                            window.__ferrum_callbacks['{}'].reject({}); \
                                            delete window.__ferrum_callbacks['{}']; \
                                        }}",
                                        id, id, error_str, id
                                    );
                                    ferrum_core::ipc::push_js_script(callback_script);
                                }
                            }
                        });
                        return;
                    }

                    let router = self.core.router();
                    
                    let seq_id = NEXT_SEQUENCE_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    get_callbacks().lock().unwrap().insert(seq_id, id.clone());
                    
                    let enforcer = self.core.enforcer();
                    let has_perm = if cmd == "event:emit" {
                        enforcer.verify_generic_permission(&cmd)
                    } else {
                        true
                    };
                    
                    tokio::spawn(async move {
                        if !has_perm {
                            let error_msg = format!("Permission denied: command '{}' is not authorized in ferrum.config.json rules", cmd);
                            let error_str = serde_json::to_string(&error_msg).unwrap_or_else(|_| "null".to_string());
                            let callback_script = format!(
                                "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                    window.__ferrum_callbacks['{}'].reject({}); \
                                    delete window.__ferrum_callbacks['{}']; \
                                }}",
                                id, id, error_str, id
                            );
                            ferrum_core::ipc::push_js_script(callback_script);
                            return;
                        }

                        // 1. Check local command handlers
                        if router.has_command(&cmd).await {
                            println!("[WebView Invoke] Executing local command: {}", cmd);
                            if let Some(result) = router.invoke_command(&cmd, args).await {
                                // Remove callback from map since we respond instantly
                                get_callbacks().lock().unwrap().remove(&seq_id);
                                
                                match result {
                                    Ok(val) => {
                                        let response_str = serde_json::to_string(&val).unwrap_or_else(|_| "null".to_string());
                                        let callback_script = format!(
                                            "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                                window.__ferrum_callbacks['{}'].resolve({}); \
                                                delete window.__ferrum_callbacks['{}']; \
                                            }}",
                                            id, id, response_str, id
                                        );
                                        ferrum_core::ipc::push_js_script(callback_script);
                                    }
                                    Err(err) => {
                                        let error_str = serde_json::to_string(&err).unwrap_or_else(|_| "null".to_string());
                                        let callback_script = format!(
                                            "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                                window.__ferrum_callbacks['{}'].reject({}); \
                                                delete window.__ferrum_callbacks['{}']; \
                                            }}",
                                            id, id, error_str, id
                                        );
                                        ferrum_core::ipc::push_js_script(callback_script);
                                    }
                                }
                            }
                        } else {
                            // 2. Delegate to PluginHost
                            println!("[WebView Invoke] Delegating command '{}' to PluginHost", cmd);
                            let req = ferrum_ipc_protocol::messages::CommandRequest {
                                name: cmd,
                                args,
                            };
                            let payload = serde_json::to_vec(&req).unwrap_or_default();
                            let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                ferrum_ipc_protocol::messages::MessageType::PluginCommand,
                                seq_id,
                                0, 0,
                                payload.len() as u32
                            );
                            let _ = router.dispatch_packet(
                                ferrum_core::ipc::ProcessIdentity::PluginHost,
                                &header,
                                &payload
                            ).await;
                        }
                    });
                }
            }
        } else {
            println!("[WebView Console] [{:?}] {}", level, message);
        }
    }
}

#[derive(Clone)]
struct RenderWaker(winit::event_loop::EventLoopProxy<FerrumAppEvent>);

impl EventLoopWaker for RenderWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        let _ = self.0.send_event(FerrumAppEvent::Wake);
    }
}

pub struct AppBuilder {
    window_builder: Option<WindowBuilder>,
    helper_binary_path: Option<PathBuf>,
    html_path: Option<PathBuf>,
    commands: HashMap<String, Box<dyn Fn(serde_json::Value) -> std::result::Result<serde_json::Value, serde_json::Value> + Send + Sync>>,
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
        let _ = shortcut_manager.register("Escape", crate::shortcut::ShortcutAction::ExitFullscreen);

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

    pub fn register_shortcut(mut self, pattern: &str, action: crate::shortcut::ShortcutAction) -> Self {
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
        router.register_command("event:emit".to_string(), move |args: serde_json::Value| {
            let event_name = args.get("event").and_then(|e| e.as_str()).map(|s| s.to_string());
            let payload = args.get("payload").cloned().unwrap_or(serde_json::Value::Null);
            if let Some(name) = event_name {
                let rt = Arc::clone(&router_clone);
                tokio::spawn(async move {
                    let _ = rt.emit_event(name, payload).await;
                });
                Ok(serde_json::Value::Null)
            } else {
                Err(serde_json::Value::String("Missing 'event' argument".to_string()))
            }
        }).await;

        let helper_path = match self.helper_binary_path {
            Some(p) => p,
            None => {
                // Determine a sane default during dev vs production
                let mut path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
                path.pop(); // Pop executable name
                // Try to find the helper next to current executable
                path.push("ferrum-helper");
                if !path.exists() {
                    // Try dev path hack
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

        core.launch_sandboxed_workers(helper_str_path).await
            .map_err(|e| FerrumError::BootstrapError(e.to_string()))?;

        let event_loop = winit::event_loop::EventLoop::<FerrumAppEvent>::with_user_event().build().map_err(|e| FerrumError::WindowBuildError(e.to_string()))?;
        
        Ok(App {
            core,
            event_loop: Some(event_loop),
            window_builder: self.window_builder.unwrap_or_default(),
            html_path: self.html_path,
            preloaded_css: self.preloaded_css,
            shortcut_manager,
            registry: self.registry,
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
}

impl App {
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    /// Exposes a reference to the centralized thread-safe window registry.
    pub fn registry(&self) -> &crate::window::WindowRegistry {
        &self.registry
    }

    /// Retrieves an active window reference by label.
    pub fn get_window(&self, label: &str) -> Option<Arc<Window>> {
        self.registry.get(label)
    }

    /// Lists the labels of all active window viewports tracking cleanly in the framework.
    pub fn list_windows(&self) -> Vec<String> {
        self.registry.list_labels()
    }

    pub fn run(mut self) -> Result<()> {
        let event_loop = self.event_loop.take().expect("Event loop already consumed");
        event_loop.set_control_flow(ControlFlow::Wait);

        // ── Embedded Asset Server ────────────────────────────────────────────
        // Start the axum static file server before the event loop begins.
        // All WebView windows will load via http://127.0.0.1:PORT/<html_path>
        // instead of file:// — enabling React/Solid/Svelte dist/ output and
        // making CDN crashes a non-issue (Vite bundles everything offline).
        let build_config = self.core.config().build.clone();
        tokio::spawn(async move {
            asset_server::start_asset_server(
                &build_config.serve_dir,
                build_config.dev_server,
            ).await;
        });
        // Give the server a brief moment to bind before the first window loads
        std::thread::sleep(std::time::Duration::from_millis(50));
        // ────────────────────────────────────────────────────────────────────

        let core_clone = Arc::clone(&self.core);
        let router = core_clone.router();
        
        // Create an IPC channel for the Renderer (WebView)
        let (tx, rx) = ipc_channel::ipc::channel::<Vec<u8>>().unwrap();
        
        // Register the Renderer node with the central router
        let router_clone = Arc::clone(&router);
        tokio::spawn(async move {
            router_clone.register_node(ferrum_core::ipc::ProcessIdentity::Renderer, tx).await;
            core_clone.run_loop().await;
        });

        // Spawn a task to listen for packets sent to the Renderer
        tokio::spawn(async move {
            while let Ok(packet) = rx.recv() {
                let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
                if packet.len() >= header_size {
                    if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
                        let payload = &packet[header_size..];
                        if header.msg_type == ferrum_ipc_protocol::messages::MessageType::CommandResponse {
                            let response_str = String::from_utf8_lossy(payload).to_string();
                            let response_json = if serde_json::from_str::<serde_json::Value>(&response_str).is_ok() {
                                response_str
                            } else {
                                serde_json::to_string(&response_str).unwrap_or_else(|_| "null".to_string())
                            };
                            
                            // Lookup the original callback ID
                            let callback_id = get_callbacks().lock().unwrap().remove(&header.sequence_id);
                            if let Some(cb_id) = callback_id {
                                let callback_script = if let Ok(val) = serde_json::from_str::<serde_json::Value>(&response_json) {
                                    if let Some(ok_val) = val.get("ok") {
                                        let ok_str = serde_json::to_string(ok_val).unwrap_or_else(|_| "null".to_string());
                                        format!(
                                            "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                                window.__ferrum_callbacks['{}'].resolve({}); \
                                                delete window.__ferrum_callbacks['{}']; \
                                            }}",
                                            cb_id, cb_id, ok_str, cb_id
                                        )
                                    } else if let Some(err_val) = val.get("err") {
                                        let err_str = serde_json::to_string(err_val).unwrap_or_else(|_| "null".to_string());
                                        format!(
                                            "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                                window.__ferrum_callbacks['{}'].reject({}); \
                                                delete window.__ferrum_callbacks['{}']; \
                                            }}",
                                            cb_id, cb_id, err_str, cb_id
                                        )
                                    } else {
                                        format!(
                                            "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                                window.__ferrum_callbacks['{}'].resolve({}); \
                                                delete window.__ferrum_callbacks['{}']; \
                                            }}",
                                            cb_id, cb_id, response_json, cb_id
                                        )
                                    }
                                } else {
                                    format!(
                                        "if (window.__ferrum_callbacks && window.__ferrum_callbacks['{}']) {{ \
                                            window.__ferrum_callbacks['{}'].resolve({}); \
                                            delete window.__ferrum_callbacks['{}']; \
                                        }}",
                                        cb_id, cb_id, response_json, cb_id
                                    )
                                };
                                ferrum_core::ipc::push_js_script(callback_script);
                            }
                        }
                    }
                }
            }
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
            rendering_context: None,
            servo: None,
            webview: None,
            html_path: self.html_path,
            cursor_pos: (0.0, 0.0),
            event_loop_proxy: proxy,
            frame_ready: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            preloaded_css: self.preloaded_css,
            shortcut_manager: self.shortcut_manager,
            modifiers: winit::keyboard::ModifiersState::default(),
            exit_requested,
            registry: self.registry.clone(),
            window_id_to_label: HashMap::new(),
            webviews: HashMap::new(),
            rendering_contexts: HashMap::new(),
            window_bridges: HashMap::new(),
        };

        event_loop.run_app(&mut runner).map_err(|e| FerrumError::WindowBuildError(e.to_string()))?;
        Ok(())
    }
}

struct AppRunner {
    core: Arc<FerrumEngineCore>,
    window: Option<Arc<Window>>,
    window_bridge: Option<FerrumWindowBridge>,
    window_builder: WindowBuilder,
    rendering_context: Option<Rc<WindowRenderingContext>>,
    servo: Option<Servo>,
    webview: Option<WebView>,
    html_path: Option<PathBuf>,
    cursor_pos: (f64, f64),
    event_loop_proxy: winit::event_loop::EventLoopProxy<FerrumAppEvent>,
    frame_ready: Arc<AtomicBool>,
    preloaded_css: Vec<String>,
    shortcut_manager: crate::shortcut::ShortcutManager,
    modifiers: winit::keyboard::ModifiersState,
    exit_requested: Arc<AtomicBool>,
    registry: crate::window::WindowRegistry,
    window_id_to_label: HashMap<winit::window::WindowId, String>,
    webviews: HashMap<winit::window::WindowId, WebView>,
    rendering_contexts: HashMap<winit::window::WindowId, Rc<WindowRenderingContext>>,
    window_bridges: HashMap<winit::window::WindowId, FerrumWindowBridge>,
}

impl AppRunner {
    fn hot_reload_config(&mut self) {
        println!("[Config] Hot-reloading config from disk...");
        let new_config = ferrum_core::host::config::FerrumConfig::load();
        
        if new_config.loaded_from_disk {
            // 1. Update Winit window attributes dynamically
            if let Some(ref window) = self.window {
                let main_config = if !new_config.windows.is_empty() {
                    new_config.windows.iter().find(|w| w.label == self.window_builder.label).unwrap_or(&new_config.window)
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
            
            // 2. Re-register shortcuts in ShortcutManager
            let mut shortcut_manager = crate::shortcut::ShortcutManager::new();
            
            // Register default built-ins first
            let _ = shortcut_manager.register("F5", crate::shortcut::ShortcutAction::Reload);
            let _ = shortcut_manager.register("Ctrl+R", crate::shortcut::ShortcutAction::Reload);
            let _ = shortcut_manager.register("F11", crate::shortcut::ShortcutAction::ToggleFullscreen);
            let _ = shortcut_manager.register("Escape", crate::shortcut::ShortcutAction::ExitFullscreen);
            
            // Register new parsed shortcuts from config file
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

            // 3. Update the capability permissions rules inside the enforcer matrix dynamically
            self.core.enforcer().update_rules(new_config.permissions.clone());

            println!("[Config] Dynamic hot-reload complete! Title, resizability, fullscreen, keybindings, and permissions updated.");
            
            // Trigger a toast notification in the WebView
            ferrum_core::ipc::push_js_script("if (window.showToast) { window.showToast('Config Hot-Reloaded successfully!'); }".to_string());
        }
    }
}

impl ApplicationHandler<FerrumAppEvent> for AppRunner {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.window.is_none() && self.webviews.is_empty() {
            let config = self.core.config();
            
            // Collect window configurations to spawn at startup.
            // If the configuration has an array of "windows" defined, we use those.
            // Otherwise, we fallback to the legacy single "window" configuration.
            let boot_windows = if config.loaded_from_disk && !config.windows.is_empty() {
                config.windows.clone()
            } else {
                let mut fallback = config.window.clone();
                // Ensure it has the default builder label if fallback
                fallback.label = self.window_builder.label.clone();
                vec![fallback]
            };

            let has_splash = boot_windows.iter().any(|w| w.label == "splash");

            for (idx, win_config) in boot_windows.into_iter().enumerate() {
                let label = win_config.label.clone();

                // If there is a splash screen, we do NOT skip the "main" window creation
                // even if visible is false, because it needs to preload in the background.
                if !config.windows.is_empty() && !win_config.visible {
                    if has_splash && label == "main" {
                        // Don't skip! We want to preload the main window in the background.
                    } else {
                        println!("[UI Engine] Skipping startup window creation for '{}' because visible is false.", label);
                        continue;
                    }
                }
                
                // If there is a splash screen, the "main" window must start hidden
                // natively in the background, regardless of its visible flag.
                let should_be_visible = if has_splash && label == "main" {
                    false
                } else {
                    win_config.visible
                };

                let mut attrs = winit::window::WindowAttributes::default()
                    .with_title(&win_config.title)
                    .with_inner_size(winit::dpi::LogicalSize::new(win_config.width, win_config.height))
                    .with_resizable(win_config.resizable)
                    .with_visible(should_be_visible)
                    .with_decorations(win_config.decorations)
                    .with_transparent(win_config.transparent);
                
                if win_config.fullscreen {
                    attrs = attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                }

                if let Ok(w) = event_loop.create_window(attrs) {
                    if should_be_visible {
                        w.set_visible(true);
                        w.focus_window();
                    }
                    w.request_redraw();

                    let window_arc = Arc::new(w);
                    let window_id = window_arc.id();
                    
                    self.registry.register(label.clone(), Arc::clone(&window_arc));
                    let bridge = FerrumWindowBridge::new(self.core.router(), Arc::clone(&window_arc));
                    
                    let display_handle = event_loop.display_handle().expect("Failed to get display handle");
                    let window_handle = window_arc.window_handle().expect("Failed to get window handle");

                    let rendering_context = Rc::new(
                        WindowRenderingContext::new(display_handle, window_handle, window_arc.inner_size())
                            .expect("Could not create WindowRenderingContext for window."),
                    );

                    rendering_context.make_current().expect("Failed to make rendering context current");

                    // Instantiate Servo if this is the first window.
                    if self.servo.is_none() {
                        let mut preferences = servo::Preferences::default();
                        preferences.layout_grid_enabled = true;
                        preferences.layout_columns_enabled = true;
                        preferences.layout_writing_mode_enabled = true;
                        preferences.layout_container_queries_enabled = true;
                        preferences.layout_css_attr_enabled = true;
                        preferences.dom_visual_viewport_enabled = true;
                        preferences.dom_adoptedstylesheet_enabled = true;

                        let waker = RenderWaker(self.event_loop_proxy.clone());
                        let servo = ServoBuilder::default()
                            .event_loop_waker(Box::new(waker))
                            .preferences(preferences)
                            .build();
                        servo.setup_logging();
                        self.servo = Some(servo);
                    }

                    let servo = self.servo.as_ref().unwrap();

                    // Resolve window URL via the embedded asset HTTP server.
                    // Falls back gracefully if server hasn't started yet.
                    let html_path_str = win_config.html_path.as_deref()
                        .unwrap_or_else(|| self.html_path.as_ref()
                            .and_then(|p| p.to_str())
                            .unwrap_or("index.html"));
                    let url = asset_server::resolve_window_url(html_path_str);

                    let delegate = Rc::new(FerrumWebViewDelegate {
                        label: label.clone(),
                        window: Arc::clone(&window_arc),
                        frame_ready: Arc::clone(&self.frame_ready),
                        core: Arc::clone(&self.core),
                        event_loop_proxy: self.event_loop_proxy.clone(),
                        visible: if has_splash && label == "main" { true } else { win_config.visible },
                    });

                    let user_content_manager = Rc::new(UserContentManager::new(servo));
                    user_content_manager.add_script(Rc::new(UserScript::from(get_injected_js(&label, win_config.decorations, win_config.transparent, win_config.fullscreen))));

                    let baseline_css = "/* Native Preloaded Baseline CSS Styles */\n\
                                         .card, .grid-item { min-height: 0; min-width: 0; }".to_string();
                    let user_stylesheet = Rc::new(servo::user_contents::UserStyleSheet::new(
                        baseline_css,
                        Url::parse("about:ferrum-default-style").unwrap(),
                    ));
                    user_content_manager.add_stylesheet(user_stylesheet);

                    for (idx_css, css_string) in self.preloaded_css.iter().enumerate() {
                        let user_stylesheet = Rc::new(servo::user_contents::UserStyleSheet::new(
                            css_string.clone(),
                            Url::parse(&format!("about:ferrum-user-style-{}", idx_css)).unwrap(),
                        ));
                        user_content_manager.add_stylesheet(user_stylesheet);
                    }

                    let webview = WebViewBuilder::new(servo, rendering_context.clone())
                        .url(url)
                        .hidpi_scale_factor(Scale::new(window_arc.scale_factor() as f32))
                        .delegate(delegate)
                        .user_content_manager(user_content_manager)
                        .build();

                    webview.show();
                    webview.resize(window_arc.inner_size());
                    servo.spin_event_loop();

                    // If this is the first (main) window, store main window properties
                    if idx == 0 {
                        self.window = Some(Arc::clone(&window_arc));
                        self.window_bridge = Some(bridge.clone());
                        self.rendering_context = Some(rendering_context.clone());
                        self.webview = Some(webview.clone());
                    }

                    self.window_id_to_label.insert(window_id, label);
                    self.webviews.insert(window_id, webview);
                    self.rendering_contexts.insert(window_id, rendering_context);
                    self.window_bridges.insert(window_id, bridge);
                }
            }
        }
    }

    fn user_event(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, event: FerrumAppEvent) {
        match event {
            FerrumAppEvent::Wake => {
                if self.exit_requested.load(Ordering::SeqCst) {
                    println!("[App] Exit requested via IPC. Terminating event loop gracefully.");
                    self.registry.unregister(&self.window_builder.label);
                    event_loop.exit();
                    return;
                }
                if let Some(ref servo) = self.servo {
                    servo.spin_event_loop();
                }
                for webview in self.webviews.values() {
                    while let Some(script) = ferrum_core::ipc::pop_js_script() {
                        webview.evaluate_javascript(script, |_| {});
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
                println!("[App] Spawning dynamic child window: '{}' (Title: '{}')", label, title);
                
                let config = self.core.config();
                let win_config_opt = config.windows.iter().find(|w| w.label == label);

                let actual_decorations = decorations;
                let actual_transparent = transparent;
                let actual_fullscreen = fullscreen;
                let actual_resizable = resizable;
                let actual_width = width;
                let actual_height = height;
                let actual_title = title;

                let mut attrs = winit::window::WindowAttributes::default()
                    .with_title(&actual_title)
                    .with_inner_size(winit::dpi::LogicalSize::new(actual_width, actual_height))
                    .with_resizable(actual_resizable)
                    .with_decorations(actual_decorations)
                    .with_transparent(actual_transparent)
                    .with_visible(false); // Start hidden to prevent white-flash stutters

                if actual_fullscreen {
                    attrs = attrs.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                }

                if let Ok(w) = event_loop.create_window(attrs) {
                    w.request_redraw();
                    
                    let window_arc = Arc::new(w);
                    let window_id = window_arc.id();
                    
                    self.registry.register(label.clone(), Arc::clone(&window_arc));
                    let bridge = FerrumWindowBridge::new(self.core.router(), Arc::clone(&window_arc));
                    
                    let display_handle = event_loop.display_handle().expect("Failed to get display handle");
                    let window_handle = window_arc.window_handle().expect("Failed to get window handle");
                    
                    let rendering_context = Rc::new(
                        WindowRenderingContext::new(display_handle, window_handle, window_arc.inner_size())
                            .expect("Could not create WindowRenderingContext for dynamic window."),
                    );
                    
                    rendering_context.make_current().expect("Failed to make rendering context current");
                    
                    // Resolve URL via the embedded asset HTTP server
                    let url = asset_server::resolve_window_url(&html_path);
                    
                    let delegate = Rc::new(FerrumWebViewDelegate {
                        label: label.clone(),
                        window: Arc::clone(&window_arc),
                        frame_ready: Arc::clone(&self.frame_ready),
                        core: Arc::clone(&self.core),
                        event_loop_proxy: self.event_loop_proxy.clone(),
                        visible: win_config_opt.map(|c| c.visible).unwrap_or(true),
                    });
                    
                    let user_content_manager = Rc::new(UserContentManager::new(self.servo.as_ref().unwrap()));
                    user_content_manager.add_script(Rc::new(UserScript::from(get_injected_js(&label, actual_decorations, actual_transparent, actual_fullscreen))));
                    
                    let webview = WebViewBuilder::new(self.servo.as_ref().unwrap(), rendering_context.clone())
                        .url(url)
                        .hidpi_scale_factor(Scale::new(window_arc.scale_factor() as f32))
                        .delegate(delegate)
                        .user_content_manager(user_content_manager)
                        .build();
                    
                    webview.show();
                    webview.resize(window_arc.inner_size());
                    
                    self.window_id_to_label.insert(window_id, label);
                    self.webviews.insert(window_id, webview);
                    self.rendering_contexts.insert(window_id, rendering_context);
                    self.window_bridges.insert(window_id, bridge);
                    
                    if let Some(ref servo) = self.servo {
                        servo.spin_event_loop();
                    }
                    
                    println!("[App] Dynamic child window fully spawned, mapped, and presenting active frames.");
                }
            }
            FerrumAppEvent::CloseWindow { label, window_id } => {
                let target_id = if let Some(id) = window_id {
                    Some(id)
                } else if let Some(ref l) = label {
                    self.window_id_to_label.iter()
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
                    self.webviews.remove(&id);
                    self.rendering_contexts.remove(&id);
                    self.window_bridges.remove(&id);

                    if self.window.as_ref().map(|w| w.id()) == Some(id) {
                        self.window = None;
                        self.window_bridge = None;
                        self.rendering_context = None;
                        self.webview = None;
                    }

                    if self.webviews.is_empty() {
                        println!("[App] No active windows remaining. Exiting event loop gracefully.");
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
        if let Some(ref servo) = self.servo {
            servo.spin_event_loop();
        }

        let webview = self.webviews.get(&window_id).cloned();
        let context = self.rendering_contexts.get(&window_id).cloned();

        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::RedrawRequested => {
                if let (Some(webview), Some(context)) = (webview, context) {
                    let _ = context.make_current();
                    if let Some(ref servo) = self.servo {
                        servo.spin_event_loop();
                    }
                    context.prepare_for_rendering();
                    webview.paint();
                    context.present();
                }
            }
            WindowEvent::Resized(physical_size) => {
                if let (Some(webview), Some(context)) = (webview, context) {
                    let _ = context.make_current();
                    self.frame_ready.store(false, Ordering::Release);
                    webview.resize(physical_size);
                    
                    if let Some(ref servo) = self.servo {
                        servo.spin_event_loop();
                        
                        let start = std::time::Instant::now();
                        while !self.frame_ready.load(Ordering::Acquire) {
                            if start.elapsed().as_millis() > 50 {
                                break;
                            }
                            servo.spin_event_loop();
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                    }
                    
                    context.prepare_for_rendering();
                    webview.paint();
                    context.present();
                    if let Some(window) = self.registry.get_by_id(&window_id) {
                        window.request_redraw();
                    }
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
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                if let Some(webview) = webview {
                    let point = DevicePoint::new(position.x as f32, position.y as f32);
                    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(webview) = webview {
                    let (dx, dy, mode) = match delta {
                        winit::event::MouseScrollDelta::LineDelta(x, y) => (x as f64 * 38.0, y as f64 * 38.0, WheelMode::DeltaLine),
                        winit::event::MouseScrollDelta::PixelDelta(pos) => (pos.x, pos.y, WheelMode::DeltaPixel),
                    };
                    let point = DevicePoint::new(self.cursor_pos.0 as f32, self.cursor_pos.1 as f32);
                    webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                        WheelDelta { x: dx, y: dy, z: 0.0, mode },
                        point.into(),
                    )));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(webview) = webview {
                    let point = DevicePoint::new(self.cursor_pos.0 as f32, self.cursor_pos.1 as f32);
                    
                    if state == winit::event::ElementState::Pressed {
                        if let Some(window) = self.registry.get_by_id(&window_id) {
                            let size = window.inner_size();
                            println!("[DEBUG MOUSE] Native Window Click -> Pos: (X: {}, Y: {}) | Window Size: (W: {}, H: {})", 
                                self.cursor_pos.0, self.cursor_pos.1, size.width, size.height);
                        }
                    }

                    let device_point: WebViewPoint = point.into();
                    let button_action = match state {
                        winit::event::ElementState::Pressed => MouseButtonAction::Down,
                        winit::event::ElementState::Released => MouseButtonAction::Up,
                    };
                    let button_type = match button {
                        winit::event::MouseButton::Left => MouseButton::Left,
                        winit::event::MouseButton::Right => MouseButton::Right,
                        winit::event::MouseButton::Middle => MouseButton::Middle,
                        _ => return,
                    };
                    webview.notify_input_event(InputEvent::MouseButton(
                        MouseButtonEvent::new(button_action, button_type, device_point),
                    ));
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let mut should_reload = false;
                if let Some(ref webview) = webview {
                    if event.state == winit::event::ElementState::Pressed {
                        if let Some(action) = self.shortcut_manager.get_action(&event.logical_key, &self.modifiers) {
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
                                            window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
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
                                        let _ = router.emit_event(
                                            "shortcut-triggered".to_string(),
                                            serde_json::json!({ "action": cmd_clone })
                                        ).await;
                                    });
                                }
                            }
                        }
                    }

                    if !should_reload {
                        let key = if let winit::keyboard::Key::Named(winit::keyboard::NamedKey::Backspace) = event.logical_key {
                            Key::Named(servo::NamedKey::Backspace)
                        } else if let Some(t) = event.text {
                            Key::Character(t.to_string())
                        } else {
                            return;
                        };

                        let key_state = match event.state {
                            winit::event::ElementState::Pressed => KeyState::Down,
                            winit::event::ElementState::Released => KeyState::Up,
                        };

                        let keyboard_event = KeyboardEvent::from_state_and_key(key_state, key);
                        webview.notify_input_event(InputEvent::Keyboard(keyboard_event));
                    }
                }

                if should_reload {
                    self.hot_reload_config();
                    if let Some(ref webview) = webview {
                        webview.reload();
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(webview) = webview {
                    webview.set_hidpi_scale_factor(Scale::new(scale_factor as f32));
                }
            }
            WindowEvent::CloseRequested => {
                println!("[App] Window CloseRequested for {:?}", window_id);
                if let Some(label) = self.window_id_to_label.remove(&window_id) {
                    self.registry.unregister(&label);
                }
                self.webviews.remove(&window_id);
                self.rendering_contexts.remove(&window_id);
                self.window_bridges.remove(&window_id);

                if self.window.as_ref().map(|w| w.id()) == Some(window_id) {
                    self.window = None;
                    self.window_bridge = None;
                    self.rendering_context = None;
                    self.webview = None;
                }

                if self.webviews.is_empty() {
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
            .invoke_handler("test_flat", |_args| {
                json!("flat_val")
            });

        // Inspect the registered commands
        let handler_ok = builder.commands.get("test_ok").expect("test_ok registered");
        let res_ok = handler_ok(json!(null));
        assert_eq!(res_ok, Ok(json!("ok_val")));

        let handler_err = builder.commands.get("test_err").expect("test_err registered");
        let res_err = handler_err(json!(null));
        assert_eq!(res_err, Err(json!("err_val")));

        let handler_flat = builder.commands.get("test_flat").expect("test_flat registered");
        let res_flat = handler_flat(json!(null));
        assert_eq!(res_flat, Ok(json!("flat_val")));
    }

    #[tokio::test]
    async fn test_event_emit_command() {
        let router = Arc::new(ferrum_core::ipc::FerrumIpcRouter::new());
        let router_clone = Arc::clone(&router);
        router.register_command("event:emit".to_string(), move |args: serde_json::Value| {
            let event_name = args.get("event").and_then(|e| e.as_str()).map(|s| s.to_string());
            let payload = args.get("payload").cloned().unwrap_or(serde_json::Value::Null);
            if let Some(name) = event_name {
                let rt = Arc::clone(&router_clone);
                tokio::spawn(async move {
                    let _ = rt.emit_event(name, payload).await;
                });
                Ok(serde_json::Value::Null)
            } else {
                Err(serde_json::Value::String("Missing 'event' argument".to_string()))
            }
        }).await;

        // Invoke "event:emit" command using router.invoke_command directly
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


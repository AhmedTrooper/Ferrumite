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
use ferrum_ipc_protocol::codec::serialize_header;
use ferrum_ipc_protocol::messages::{
    MessageHeader, MessageType, ProcessEventKind, ProcessEventPayload, WindowCommandPayload,
    WindowConfig, WindowCreatePayload,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::asset_server;

/// Trait that lets a `invoke_handler` callback's return value be
/// converted into a `Result<Value, Value>` so the JS Promise resolves
/// or rejects on the right side. `serde_json::Value` is the trivial
/// pass-through; `Result<T, E>` is the common case (Ok resolves, Err
/// rejects); `()` and bare string/number returns resolve to the
/// wrapped JSON value; [`InvokeError`] serialises into the canonical
/// `{ "code": u16, "message": String }` envelope so the shim can
/// inspect the structured code in `catch (e) { ... }` blocks.
///
/// Wire contract — P-26:
///   Ok arm  → `{"ok": <value>}` or `<value>` (legacy, see below)
///   Err arm → `{"err": <value>}` (legacy) **or** `{"code": u16, "message": String}`
///             (canonical [`InvokeError`] envelope).
///   The shim's envelope unpacker accepts both shapes for backwards
///   compatibility — old handlers using raw `serde_json::Value` errors
///   continue to reject the Promise with the raw `{"err": ...}`
///   value, while new handlers returning `Err(InvokeError { code, message })`
///   reject with `{"code": <n>, "message": <str>}` so JS can do
///   `catch (e) { if (e.code === 404) ... }` without parsing strings.
pub trait IntoInvokeResponse {
    fn into_response(self) -> std::result::Result<serde_json::Value, serde_json::Value>;
}

impl IntoInvokeResponse for serde_json::Value {
    fn into_response(self) -> std::result::Result<serde_json::Value, serde_json::Value> {
        Ok(self)
    }
}

impl IntoInvokeResponse for () {
    fn into_response(self) -> std::result::Result<serde_json::Value, serde_json::Value> {
        Ok(serde_json::Value::Null)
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

/// Canonical error envelope for invoke commands (P-26).
///
/// Returning `Err(InvokeError { code, message })` from a handler
/// rejects the JS Promise with `{ "code": <n>, "message": <str> }`
/// instead of the legacy `{"err": <raw>}`. JS code can pattern-match
/// on `e.code` instead of string-parsing `e.message`.
///
/// `code` follows HTTP-style semantics for consistency: 4xx for
/// caller errors (bad args, denied), 5xx for server/runtime errors.
/// The framework reserves the lower range for built-in error codes:
///
/// - 4001 → permission denied
/// - 4004 → not found
/// - 4000 → invalid payload
///
/// User codes are encouraged to live in the 1000–3999 range or the
/// 4096–65535 range so they never collide with framework reserves.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct InvokeError {
    pub code: u16,
    pub message: String,
}

impl InvokeError {
    pub fn new(code: u16, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Reserved framework code 4001 — caller's invoke was rejected by
    /// the capability enforcer. Mirrors the runtime path that produces
    /// `{"err": "Permission denied: <id>"}` today; the canonical
    /// envelope keeps the human-readable string in `message` so
    /// existing log scrapers don't break.
    pub fn permission_denied(permission_id: &str) -> Self {
        Self::new(4001, format!("Permission denied: {permission_id}"))
    }

    /// Reserved framework code 4004 — the requested resource was not
    /// found (e.g. `process:get` for a missing id, `fs:stat` for a
    /// missing path).
    pub fn not_found(what: &str) -> Self {
        Self::new(4004, format!("not found: {what}"))
    }

    /// Reserved framework code 4000 — the request payload could not be
    /// deserialised into the expected shape.
    pub fn invalid_payload(detail: impl Into<String>) -> Self {
        Self::new(4000, detail.into())
    }
}

impl serde::Serialize for InvokeError {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = ser.serialize_struct("InvokeError", 2)?;
        s.serialize_field("code", &self.code)?;
        s.serialize_field("message", &self.message)?;
        s.end()
    }
}

impl From<(u16, &str)> for InvokeError {
    fn from((code, message): (u16, &str)) -> Self {
        Self {
            code,
            message: message.to_string(),
        }
    }
}

/// Builder for the application. Configure window options, command
/// handlers, and the path to the `ferrum-helper` binary, then call
/// `.build().await?.run()` to spawn the helper process and block
/// until the user closes the winit window.
type InvokeHandler = Box<
    dyn Fn(serde_json::Value) -> std::result::Result<serde_json::Value, serde_json::Value>
        + Send
        + Sync,
>;
type RegisteredCommand = (Option<String>, InvokeHandler);

pub struct AppBuilder {
    window_builder: Option<WindowBuilder>,
    helper_binary_path: Option<PathBuf>,
    html_path: Option<PathBuf>,
    /// User-supplied invoke commands. Each entry carries an optional
    /// `required_permission` identifier; when present, the enforcer
    /// gates the command on `verify_generic_permission(permission_id)`
    /// before the user's handler runs. P-05.
    commands: HashMap<String, RegisteredCommand>,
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
    pub fn app_process_mode(self, _enabled: bool) -> Self {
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
        self.commands.insert(name.into(), (None, Box::new(wrapped)));
        self
    }

    /// Register a command gated on a capability identifier. The
    /// `enforcer` will reject the call before the handler runs unless
    /// `permission_id` matches a rule in `ferrum.config.json`'s
    /// `permissions.rules` (or a `window:all` wildcard for window:*
    /// identifiers). P-05.
    pub fn gated_invoke_handler<F, R>(
        mut self,
        name: impl Into<String>,
        permission_id: impl Into<String>,
        handler: F,
    ) -> Self
    where
        F: Fn(serde_json::Value) -> R + Send + Sync + 'static,
        R: IntoInvokeResponse + 'static,
    {
        let permission_id = permission_id.into();
        let wrapped = move |args: serde_json::Value| -> std::result::Result<serde_json::Value, serde_json::Value> {
            let res = handler(args);
            res.into_response()
        };
        self.commands
            .insert(name.into(), (Some(permission_id), Box::new(wrapped)));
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
        let core_for_handlers = Arc::clone(&core);
        for (name, (required_permission, handler)) in self.commands {
            // Wrap the user's handler with a capability check if a
            // permission identifier was supplied via
            // `gated_invoke_handler`. P-05.
            if let Some(permission_id) = required_permission {
                let permission_id_check = permission_id.clone();
                let core_check = Arc::clone(&core_for_handlers);
                let user_handler = handler;
                let wrapped = move |args: serde_json::Value| -> std::result::Result<
                    serde_json::Value,
                    serde_json::Value,
                > {
                    if !core_check
                        .enforcer()
                        .verify_generic_permission(&permission_id_check)
                    {
                        return Err(serde_json::Value::String(format!(
                            "Permission denied: {}",
                            permission_id_check
                        )));
                    }
                    user_handler(args)
                };
                router.register_command(name, wrapped);
            } else {
                router.register_command(name, handler);
            }
        }

        // Register the framework's built-in commands (event:emit,
        // window:*). The app process forwards JS ⇄ Rust invokes to
        // Main's router, which dispatches to these handlers.
        let router_clone = router.clone();
        let core_for_emit = Arc::clone(&core);
        router.register_command("event:emit".to_string(), move |args: serde_json::Value| {
            let event_name = args
                .get("event")
                .and_then(|e| e.as_str())
                .map(|s| s.to_string());
            let payload = args
                .get("payload")
                .cloned()
                .unwrap_or(serde_json::Value::Null);

            if !core_for_emit
                .enforcer()
                .verify_generic_permission("event:emit")
            {
                return Err(serde_json::Value::String(
                    "Permission denied: event:emit".to_string(),
                ));
            }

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
        });

        // Register the real `window:*` family. Each handler validates
        // the corresponding capability via the enforcer, then dispatches
        // a `WindowCommand` IPC packet to the helper process which owns
        // the winit `Window` and executes the operation. Query commands
        // (`is_visible`, `is_maximized`, `is_minimized`) additionally
        // await a `WindowQueryResult` reply via the router.
        let router_for_window = router.clone();
        let core_for_window = Arc::clone(&core);

        // Map JS command names → internal WindowCommand names. Keep
        // them aligned with the strings the helper expects in
        // `AppProcess::dispatch_window_command`.
        let window_commands: &[(&str, &str)] = &[
            ("window:drag", "drag"),
            ("window:minimize", "minimize"),
            ("window:maximize", "maximize"),
            ("window:set_decorations", "set_decorations"),
            ("window:set_resizable", "set_resizable"),
            ("window:set_title", "set_title"),
            ("window:set_fullscreen", "set_fullscreen"),
            ("window:resize", "resize"),
            ("window:move", "move"),
            ("window:set_min_size", "set_min_size"),
            ("window:set_max_size", "set_max_size"),
            ("window:center", "center"),
            ("window:set_vibrancy", "set-vibrancy"),
            ("window:show", "show"),
            ("window:hide", "hide"),
            ("window:focus", "focus"),
            ("window:close", "close"),
            ("window:go-back", "go_back"),
            ("window:go-forward", "go_forward"),
            ("window:reload", "reload"),
            ("window:always_on_top", "always_on_top"),
            ("window:set_icon", "set_icon"),
            ("window:set_theme", "set_theme"),
        ];

        for (invoke_name, internal_cmd) in window_commands {
            let router_inner = router_for_window.clone();
            let core_inner = Arc::clone(&core_for_window);
            let internal_cmd = (*internal_cmd).to_string();
            router.register_command(
                (*invoke_name).to_string(),
                move |args: serde_json::Value| {
                    // Permission check: identifier is the full invoke
                    // name (e.g. "window:minimize"). The user must
                    // register it in `ferrum.config.json` permissions,
                    // or include a `window:all` rule.
                    let permission_id = format!("window:{}", internal_cmd);
                    if !core_inner
                        .enforcer()
                        .verify_generic_permission(&permission_id)
                    {
                        return Err(serde_json::Value::String(format!(
                            "Permission denied: {}",
                            permission_id
                        )));
                    }

                    let label = args
                        .get("label")
                        .and_then(|v| v.as_str())
                        .unwrap_or("main")
                        .to_string();

                    dispatch_window_command(&router_inner, &label, &internal_cmd, args);
                    Ok(serde_json::Value::Null)
                },
            );
        }

        // `window:create` is special — it accepts a full `WindowConfig`
        // payload and creates a new window via the helper. Priority
        // cascade: JS arg > matching entry in `windows[]` config >
        // default WindowConfig.
        let router_for_create = router.clone();
        let core_for_create = Arc::clone(&core);
        router.register_command(
            "window:create".to_string(),
            move |args: serde_json::Value| {
                if !core_for_create
                    .enforcer()
                    .verify_generic_permission("window:create")
                {
                    return Err(serde_json::Value::String(
                        "Permission denied: window:create".to_string(),
                    ));
                }

                let config = resolve_window_create_config(&core_for_create, args);
                // Resolve the HTML path against the asset server so
                // the helper has a fully-qualified URL to load.
                let url = config
                    .html_path
                    .as_deref()
                    .map(|p| crate::asset_server::resolve_window_url(p).to_string());
                let payload = match serde_json::to_vec(&WindowCreatePayload {
                    config: config.clone(),
                    url: url.clone(),
                    runtime: true,
                }) {
                    Ok(p) => p,
                    Err(_) => {
                        return Err(serde_json::Value::String(
                            "Failed to serialize window:create payload".to_string(),
                        ));
                    }
                };
                let header =
                    MessageHeader::new(MessageType::WindowCreate, 0, 0, 0, payload.len() as u32);
                let mut pkt = serialize_header(&header).to_vec();
                pkt.extend_from_slice(&payload);

                // Send via a small local tokio runtime — we're in a
                // sync closure inside an async router.
                let router_inner = router_for_create.clone();
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("Failed to build local tokio runtime for window:create");
                    rt.block_on(async move {
                        use ferrum_core::ipc::IpcRouterError;
                        let _ = router_inner
                            .dispatch_packet(ProcessIdentity::App, &header, &payload)
                            .await
                            .map_err(|e: IpcRouterError| {
                                eprintln!("[Main] window:create dispatch error: {:?}", e);
                            });
                    });
                });

                Ok(serde_json::Value::String(config.label))
            },
        );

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

    /// Returns a shared [`ferrum_net::ProxyClient`] keyed by `caller`
    /// (typically a window label or `"main"`). Outbound HTTP from the
    /// asset server, plugins, or any custom Rust-side module should
    /// route through this client so the active proxy configuration is
    /// honoured.
    pub fn proxy_client(
        &self,
        caller: Option<&str>,
    ) -> std::result::Result<ferrum_net::ProxyClient, ferrum_net::ProxyError> {
        self.core
            .proxy_registry()
            .client(caller.map(|s| s.to_string()))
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
    pub fn run(self) -> Result<()> {
        let policy_str = match self.core.config().security.sandbox {
            ferrum_core::host::config::SandboxPolicy::Strict => "strict",
            ferrum_core::host::config::SandboxPolicy::BestEffort => "best_effort",
            ferrum_core::host::config::SandboxPolicy::Off => "off",
        };
        unsafe {
            std::env::set_var("FERRUMITE_SANDBOX_POLICY", policy_str);
        }

        // ── Embedded Asset Server ────────────────────────────────────────
        let build_config = self.core.config().build.clone();
        let security_csp = self.core.config().security.csp.clone();
        let dev_server = std::env::var("FERRUM_DEV_SERVER")
            .ok()
            .or(build_config.dev_server.clone());
        let dev_mode = std::env::var("FERRUM_DEV").as_deref() == Ok("1");
        let use_ferrum_protocol =
            should_use_ferrum_protocol(&build_config, dev_server.as_deref(), dev_mode);
        if use_ferrum_protocol {
            unsafe {
                std::env::set_var("FERRUM_ASSET_PROTOCOL", "ferrum");
            }
        } else {
            let serve_dir = build_config.serve_dir.clone();
            tokio::spawn(async move {
                let csp_opt = if security_csp.is_empty() {
                    None
                } else {
                    Some(security_csp)
                };
                asset_server::start_asset_server(&serve_dir, dev_server, csp_opt).await;
            });
        }
        // Wait for the asset server to bind its ephemeral port. We
        // poll `OnceLock::get()` for up to 5 seconds — `start_asset_server`
        // is async and we can't `await` it directly because `App::run`
        // is sync. The previous `std::thread::sleep(50ms)` was a
        // race-condition smell; this replaces it with a real wait.
        let mut waited_ms = 0u64;
        while !use_ferrum_protocol && asset_server::port().is_none() && waited_ms < 5000 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            waited_ms += 10;
        }
        let bundle_asset_root = resolve_serve_dir_for_helper(&build_config.serve_dir)?;
        let font_asset_base = if use_ferrum_protocol {
            "ferrum://app".to_string()
        } else {
            crate::asset_server::get_internal_asset_base_url()
        };
        unsafe {
            std::env::set_var("FERRUM_BUNDLE_ASSET_ROOT", &bundle_asset_root);
            std::env::set_var("FERRUM_FONT_ASSET_BASE", font_asset_base);
        }

        // ── Core run-loop (Main-side IPC router + plugin broker) ─
        let core_clone = Arc::clone(&self.core);
        tokio::spawn(async move {
            core_clone.run_loop().await;
        });

        // ── Single-instance + deep-link acquisition ─────────────────
        // Acquired BEFORE spawning the helper so a secondary instance
        // exits immediately without paying the cost of forking the
        // helper binary. The forwarder thread drains secondary
        // events into the IPC router, so the App process surfaces
        // them as CustomEvents on every WebView.
        let raw_argv: Vec<String> = std::env::args().collect();
        let dl_cfg_opt = self.core.config().deep_links.clone();
        if let Some(dl_cfg) = dl_cfg_opt {
            if dl_cfg.disabled {
                eprintln!("[Main] single-instance disabled via ferrum.config.json");
            } else {
                let bundle_id = dl_cfg
                    .bundle_id
                    .clone()
                    .or_else(|| self.core.config().bundle_id.clone())
                    .unwrap_or_else(|| dl_cfg.effective_bundle_id(&self.core.config().app.name));
                let cfg = ferrum_single_instance::DeepLinkConfig::new(dl_cfg.schemes.clone());
                let argv = raw_argv.clone();
                let router_for_si = self.core.router();
                match acquire_single_instance_for_launch(&bundle_id, &cfg, &argv) {
                    Ok(ferrum_single_instance::InstanceStatus::Primary(primary)) => {
                        eprintln!("[Main] single-instance primary acquired for {}", bundle_id);
                        // Cold-start deep links = argv entries that
                        // match a scheme. These are forwarded once
                        // via `DeepLinkEvent` (origin=ColdStart).
                        let cold_links = ferrum_single_instance::deep_link_entries(&argv, &cfg);
                        if !cold_links.is_empty() {
                            ferrum_core::forward_cold_start_deep_links(
                                Arc::clone(&router_for_si),
                                cold_links,
                                argv.clone(),
                            );
                        }
                        // Spawn the per-event forwarder thread. The
                        // primary handle is moved into it; the OS
                        // lock is held until the process exits.
                        ferrum_core::spawn_single_instance_forwarder(
                            Arc::clone(&router_for_si),
                            primary,
                        );
                    }
                    Ok(ferrum_single_instance::InstanceStatus::Secondary(_sec)) => {
                        eprintln!(
                            "[Main] another instance owns {}; forwarded argv and exiting",
                            bundle_id
                        );
                        // Exit cleanly. The framework's normal
                        // shutdown path (process_registry tree-kill,
                        // OS lock release via process exit, etc.)
                        // is unnecessary because we're a throwaway
                        // secondary. Just return Ok so the user's
                        // `main()` finishes without a panic.
                        self.core.trigger_shutdown();
                        return Ok(());
                    }
                    Err(e) => {
                        eprintln!(
                            "[Main] single-instance acquisition failed: {e}; continuing without it"
                        );
                    }
                }
            }
        }

        // ── Spawn the helper process ─────────────────────────────────
        let helper_path = self.locate_helper_binary();
        let helper_str_path = helper_path
            .to_str()
            .ok_or_else(|| FerrumError::BootstrapError("Invalid helper path".to_string()))?;

        let first_config = build_first_window_config(
            &self.window_builder,
            self.html_path.as_ref(),
            &self.core.config(),
        );
        let mut attempts = 0;
        let mut crashed_helper_pid = None;
        let helper_restart = self.core.config().app.helper_restart.clone();

        loop {
            // Create a one-shot OS-level IPC server. The helper connects
            // to it via `IpcSender::connect(name)`, performs the standard
            // `HandshakeMessage` exchange, and runs the winit + Servo +
            // `WindowRenderingContext` loop on its own thread.
            let (server_name, server) = ferrum_core::ipc::FerrumIpcRouter::create_bootstrap_link()
                .map_err(|e| FerrumError::BootstrapError(format!("bootstrap link: {e:?}")))?;

            println!("[Main] Spawning app process via {:?}", helper_str_path);

            let app_name = self.core.config().app.name.clone();
            let app_name_kebab = app_name.to_lowercase().replace(" ", "-");

            let mut child_command = std::process::Command::new(helper_str_path);
            child_command
                .arg("--type=app")
                .arg(format!("--bootstrap-channel={}", server_name))
                .env("FERRUM_APP_NAME", app_name_kebab)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            if use_ferrum_protocol {
                child_command.env("FERRUM_ASSET_ROOT", &bundle_asset_root);
            } else {
                child_command.env(
                    "FERRUM_LOCAL_ASSET_URL",
                    crate::asset_server::get_internal_asset_base_url(),
                );
            }
            let mut child = child_command.spawn().map_err(|e| {
                FerrumError::BootstrapError(format!(
                    "Failed to spawn ferrum-helper --type=app: {e}"
                ))
            })?;
            eprintln!("[Main] helper child spawned (pid={:?})", child.id());

            // Bring the helper under the framework's process registry so
            // `app:quit` / `process:shutdown-all` can tree-terminate it
            // alongside any user-spawned children. We do this *after*
            // spawn because the helper uses bespoke stdio (custom
            // stdout/stderr forwarding below) that the registry shouldn't
            // touch.
            let helper_pid = child.id();
            let helper_process_id = self.core.process_registry().register_existing(
                helper_pid,
                helper_str_path.to_string(),
                vec![
                    "--type=app".to_string(),
                    format!("--bootstrap-channel={}", server_name),
                ],
                ferrum_process_registry::ParentRef::None,
                Some("ferrum-helper".to_string()),
                /* kill_on_parent_exit */ true,
            );

            // accept() is called synchronously on the main thread right
            // after spawning the child. The helper is already running and
            // will connect shortly; accept() blocks until the connection
            // arrives. We deliberately do NOT use a spawned thread for
            // accept because of a race where the helper's HandshakeMessage
            // send completes before the thread is scheduled, causing
            // `Io(UnexpectedEof)`.
            let handshake_thread = server.accept();

            // Forward the helper's stdout/stderr to our stdout/stderr so
            // the app's logs are visible in the same stream as Main's.
            if let Some(mut out) = child.stdout.take() {
                std::thread::spawn(move || {
                    use std::io::{Read, Write};
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = out.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let _ = std::io::stdout().write_all(&buf[..n]);
                        let _ = std::io::stdout().flush();
                    }
                });
            }
            if let Some(mut err) = child.stderr.take() {
                std::thread::spawn(move || {
                    use std::io::{Read, Write};
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = err.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let _ = std::io::stderr().write_all(&buf[..n]);
                        let _ = std::io::stderr().flush();
                    }
                });
            }

            // accept() ran synchronously on the main thread and returned a
            // `(IpcReceiver<HandshakeMessage>, HandshakeMessage)`. The
            // IpcReceiver is for any *additional* HandshakeMessages the
            // helper might send (none in our protocol), so we drop it.
            let (_helper_rx, handshake) = handshake_thread
                .map_err(|e| FerrumError::BootstrapError(format!("accept failed: {e:?}")))?;
            let helper_sender = handshake.sender;
            let helper_reply = handshake.reply_sender;
            // Build the Main-side parent channel and ship its sender to the
            // helper. We KEEP the receiver side so we can drain packets the
            // helper sends us (invoke commands, etc.) into the router's
            // incoming queue.
            let (parent_tx, parent_rx) = ipc_channel::ipc::channel::<Vec<u8>>()
                .map_err(|e| FerrumError::BootstrapError(format!("parent channel: {e:?}")))?;
            helper_reply
                .send(parent_tx)
                .map_err(|e| FerrumError::BootstrapError(format!("parent_tx send: {e:?}")))?;
            let incoming_tx_for_helper = self.core.router().get_incoming_tx();
            std::thread::spawn(move || {
                while let Ok(packet) = parent_rx.recv() {
                    if incoming_tx_for_helper
                        .blocking_send((ProcessIdentity::App, packet))
                        .is_err()
                    {
                        break;
                    }
                }
                eprintln!("[Main] helper→Main listener terminated");
            });
            let core_for_register = Arc::clone(&self.core);
            // `register_node` is async; we use a small local tokio runtime
            // to drive it from this sync context. We synchronously wait
            // for registration to complete before dispatching any
            // WindowCreate / WindowCommand packets, otherwise the early
            // dispatches race against the router's senders map and fail
            // with `NodeNotRegistered`.
            std::thread::Builder::new()
                .name("app-helper-register".into())
                .spawn(move || {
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
                })
                .map_err(|e| FerrumError::BootstrapError(format!("spawn register thread: {e}")))?
                .join()
                .map_err(|_| FerrumError::BootstrapError("register thread panicked".to_string()))?;
            eprintln!("[Main] helper registered as ProcessIdentity::App");
            dispatch_helper_lifecycle_event(
                &self.core,
                ProcessEventKind::HelperStarted,
                helper_pid,
            );

            let watchdog_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let watchdog_stop_thread = Arc::clone(&watchdog_stop);
            let watchdog_core = Arc::clone(&self.core);
            let watchdog_registry = self.core.process_registry();
            let watchdog_cfg = helper_restart.clone();
            std::thread::Builder::new()
                .name("app-helper-watchdog".into())
                .spawn(move || {
                    let interval = std::time::Duration::from_millis(
                        watchdog_cfg.watchdog_interval_ms.max(100),
                    );
                    let timeout = std::time::Duration::from_millis(
                        watchdog_cfg
                            .watchdog_timeout_ms
                            .max(interval.as_millis() as u64),
                    );
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("build app-helper watchdog runtime");
                    let mut nonce = 1u64;
                    while !watchdog_stop_thread.load(std::sync::atomic::Ordering::Acquire) {
                        std::thread::sleep(interval);
                        if watchdog_stop_thread.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        nonce = nonce.wrapping_add(1).max(1);
                        let payload = match serde_json::to_vec(
                            &ferrum_ipc_protocol::messages::WatchdogPayload { nonce },
                        ) {
                            Ok(payload) => payload,
                            Err(_) => break,
                        };
                        let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                            ferrum_ipc_protocol::messages::MessageType::WatchdogPing,
                            0,
                            0,
                            0,
                            payload.len() as u32,
                        );
                        let sent = rt.block_on(watchdog_core.router().dispatch_packet(
                            ferrum_core::ipc::ProcessIdentity::App,
                            &header,
                            &payload,
                        ));
                        if sent.is_err() {
                            break;
                        }
                        let deadline = std::time::Instant::now() + timeout;
                        while std::time::Instant::now() < deadline {
                            if watchdog_core.app_watchdog_pong() == nonce {
                                break;
                            }
                            if watchdog_stop_thread.load(std::sync::atomic::Ordering::Acquire) {
                                return;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(25));
                        }
                        if watchdog_core.app_watchdog_pong() != nonce
                            && !watchdog_stop_thread.load(std::sync::atomic::Ordering::Acquire)
                        {
                            eprintln!("[Main] App helper watchdog timed out; terminating helper");
                            dispatch_helper_lifecycle_event(
                                &watchdog_core,
                                ProcessEventKind::WatchdogTimeout,
                                helper_pid,
                            );
                            let _ = watchdog_registry.kill_tree(helper_process_id, 250);
                            break;
                        }
                    }
                })
                .map_err(|e| FerrumError::BootstrapError(format!("spawn app watchdog: {e}")))?;

            // ── P-25: Send security policy to the helper ────────────────────
            // Dispatch the security policy right after registration so
            // the helper's `SharedDelegateState::security_policy` is
            // populated before any window is created and any navigation
            // can occur.
            let security = self.core.config().security.clone();
            let policy_payload = ferrum_ipc_protocol::messages::SecurityPolicyPayload {
                csp: security.csp.clone(),
                allow_navigation: security.allow_navigation.clone(),
                allow_ipc: security.allow_ipc.clone(),
            };
            if let Ok(payload_bytes) = serde_json::to_vec(&policy_payload) {
                let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                    ferrum_ipc_protocol::messages::MessageType::ApplySecurityPolicy,
                    0,
                    0,
                    0,
                    payload_bytes.len() as u32,
                );
                let core_for_policy = Arc::clone(&self.core);
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("Failed to build local tokio runtime for security policy");
                    rt.block_on(async move {
                        if let Err(e) = core_for_policy
                            .router()
                            .dispatch_packet(ProcessIdentity::App, &header, &payload_bytes)
                            .await
                        {
                            eprintln!("[Main] P-25 security policy dispatch error: {:?}", e);
                        } else {
                            eprintln!(
                                "[Main] P-25 security policy sent: csp={:?} allow_nav={:?}",
                                security.csp, security.allow_navigation
                            );
                        }
                    });
                });
            }

            // ── P-21: plugin mesh boot ─────────────────────────────────
            // If `ferrum.config.json` declares plugin instances, spawn
            // `ferrum-helper --type=plugin-broker` and register it as
            // `ProcessIdentity::PluginBroker`, then dispatch a
            // `PluginSpawn` packet per instance. Failures here are logged
            // and skipped — they must NOT prevent the App window from
            // opening. An empty `plugins.instances` block leaves the
            // boot path byte-identical to the pre-P-21 baseline (broker
            // never spawned, no IPC chatter).
            if !self.core.config().plugins.instances.is_empty() {
                match spawn_plugin_broker_and_instances(helper_str_path, &self.core) {
                    Ok(spawned) => {
                        eprintln!(
                            "[Main] plugin mesh booted: broker pid={:?}, workers={}",
                            spawned.broker_pid,
                            spawned.workers.len()
                        );
                    }
                    Err(e) => {
                        eprintln!(
                            "[Main] plugin mesh boot failed (continuing without plugins): {e}"
                        );
                    }
                }
            }

            // ── Multi-window boot ───────────────────────────────────────
            // Build the first window's config from the AppBuilder's
            // WindowBuilder + html_path + the matching entry in `windows[]`
            // (if any). Send it as a `WindowCreate` IPC packet so the
            // helper can construct the first winit Window + WebView on
            // its event-loop thread.
            // `first_config` is defined outside the loop to be reused on restart.
            let mut configured_windows = vec![first_config.clone()];

            // Send `WindowCreate` for any additional `windows[]` entries
            // that are `visible: true` (lazy-spawn: `visible: false`
            // entries are skipped and only created on demand via
            // `window:create`).
            let extra_windows: Vec<WindowConfig> = self
                .core
                .config()
                .windows
                .iter()
                .filter(|w| w.label != first_config.label && w.visible)
                .cloned()
                .collect();
            configured_windows.extend(extra_windows);
            let configured_labels: std::collections::HashSet<String> = configured_windows
                .iter()
                .map(|window| window.label.clone())
                .collect();
            configured_windows.extend(
                self.core
                    .runtime_windows()
                    .into_iter()
                    .filter(|window| !configured_labels.contains(window.label.as_str())),
            );
            let mut restored_windows = Vec::with_capacity(configured_windows.len());
            let mut restored_configured_windows = Vec::new();
            let mut restored_runtime_windows = Vec::new();
            self.core.begin_window_creation_generation();
            for window in configured_windows {
                let label = window.label.clone();
                let runtime = !configured_labels.contains(label.as_str());
                if let Err(error) = dispatch_window_create_blocking(&self.core, window, runtime) {
                    watchdog_stop.store(true, std::sync::atomic::Ordering::Release);
                    let _ = self
                        .core
                        .process_registry()
                        .kill_tree(helper_process_id, 250);
                    let _ = child.wait();
                    unregister_app_node(&self.core)?;
                    self.core.trigger_shutdown();
                    return Err(error);
                }
                restored_windows.push(label.clone());
                if runtime {
                    restored_runtime_windows.push(label);
                } else {
                    restored_configured_windows.push(label);
                }
            }
            if let Err(error) =
                wait_for_window_creation_acknowledgements(&self.core, &restored_windows)
            {
                watchdog_stop.store(true, std::sync::atomic::Ordering::Release);
                let _ = self
                    .core
                    .process_registry()
                    .kill_tree(helper_process_id, 250);
                let _ = child.wait();
                unregister_app_node(&self.core)?;
                self.core.trigger_shutdown();
                return Err(error);
            }

            if let Some(previous_pid) = crashed_helper_pid.take() {
                dispatch_helper_recovered_event(
                    &self.core,
                    attempts,
                    previous_pid,
                    helper_pid,
                    restored_windows,
                    restored_configured_windows,
                    restored_runtime_windows,
                );
            }

            // ── Auto-updater boot ───────────────────────────────────────
            // Two steps: (1) open the rollback registry so the per-boot
            // liveness probe starts ticking; (2) spawn a low-priority
            // background check that — if it finds a newer manifest and
            // `auto_apply` is set — kicks off the staged download.
            if let Some(upd_cfg) = self.core.config().updater.clone() {
                // (1) Rollback registry: registers the current build as
                // "booted, awaiting `mark_good()`". The 30-second window
                // gives the WebView time to call
                // `window.ferrum.invoke('app:mark-boot-good')` (or we mark
                // it implicitly after a stable first frame).
                //
                // P-20: install the registry handle on the engine so the
                // `app:mark-boot-good` invoke command and the Rust-side
                // `core.mark_boot_good()` both target the same registry.
                let app_dir = self.core.updater().app_dir();
                let version = self.core.config().app.version.clone();
                let (open_outcome, registry) =
                    ferrum_updater::RollbackRegistry::open(&app_dir, &version);
                self.core
                    .set_rollback_registry(std::sync::Arc::new(registry));
                match open_outcome {
                    ferrum_updater::RollbackOpen::Fresh => {
                        eprintln!("[Main] rollback registry opened (fresh; awaiting mark_good)");
                    }
                    ferrum_updater::RollbackOpen::Needed { failed_build } => {
                        eprintln!(
                            "[Main] rollback registry flagged `Needed` — build '{}' was bad; reverting",
                            failed_build
                        );
                        if let Err(e) =
                            ferrum_updater::rollback::perform_rollback_blocking(&app_dir)
                        {
                            eprintln!("[Main] rollback failed: {e}");
                        }
                    }
                    ferrum_updater::RollbackOpen::Error(msg) => {
                        eprintln!("[Main] rollback registry reported an error: {msg}; ignoring");
                    }
                }

                // (2) On-launch check. Best-effort: never blocks the user
                // from interacting with the app. If a manifest is found
                // and `auto_apply` is true, the updater runtime kicks off
                // a download in the background.
                if upd_cfg.check_on_launch {
                    let cfg_clone = upd_cfg.clone();
                    let current_version = self.core.config().app.version.clone();
                    let router_for_update = self.core.router();
                    let runtime_for_update = self.core.updater();
                    let registry_for_update = self.core.process_registry();
                    std::thread::Builder::new()
                    .name("ferrum-on-launch-update".into())
                    .spawn(move || {
                        let rt = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .expect("updater: build local runtime");
                        rt.block_on(async move {
                            // Build a transient proxy client for
                            // the manifest fetch.
                            let proxy = match ferrum_net::ProxyRegistry::new()
                                .client(Some("updater-launch".to_string()))
                            {
                                Ok(p) => p,
                                Err(e) => {
                                    eprintln!("[updater] proxy client: {e}");
                                    return;
                                }
                            };
                            // Build a sink that just forwards events
                            // to the App via the router.
                            let _router_for_sink = router_for_update.clone();
                            // The actual download progress is published
                            // by `run_updater_download` below via its
                            // own internal sink; here we only fetch
                            // the manifest and surface it to JS.
                            let _ = _router_for_sink;
                            match ferrum_updater::check_for_update(
                                &cfg_clone,
                                &current_version,
                                &proxy,
                            ).await {
                                Ok(Some(manifest)) => {
                                    // Surface to JS.
                                    ferrum_core::publish_update_available(
                                        &router_for_update,
                                        &manifest,
                                    );
                                    // Stage the download if auto-apply is configured (any
                                    // strategy other than `Manual` means
                                    // the framework should fetch it
                                    // proactively; the user only
                                    // controls the swap moment).
                                    if !matches!(
                                        cfg_clone.auto_apply,
                                        ferrum_updater::ApplyStrategy::Manual
                                    ) {
                                        let app_dir = runtime_for_update.app_dir();
                                        let manifest_clone = manifest.clone();
                                        let cfg_clone2 = cfg_clone.clone();
                                        let router_clone = router_for_update.clone();
                                        let runtime_clone = runtime_for_update.clone();
                                        let registry_clone = registry_for_update.clone();
                                        std::thread::Builder::new()
                                            .name("ferrum-on-launch-download".into())
                                            .spawn(move || {
                                                let rt = tokio::runtime::Builder::new_current_thread()
                                                    .enable_all()
                                                    .build()
                                                    .expect("updater: build download runtime");
                                                rt.block_on(async move {
                                                    ferrum_core::run_updater_download(
                                                        manifest_clone,
                                                        cfg_clone2,
                                                        app_dir,
                                                        runtime_clone,
                                                        router_clone,
                                                        registry_clone,
                                                        ferrum_updater::ApplyStrategy::OnQuit,
                                                    ).await;
                                                });
                                            })
                                            .ok();
                                    }
                                    runtime_for_update.store_manifest(
                                        manifest,
                                        cfg_clone.auto_apply,
                                    );
                                }
                                Ok(None) => {
                                    // No update available — nothing to do.
                                }
                                Err(e) => {
                                    eprintln!("[updater] on-launch check failed: {e}");
                                }
                            }
                        });
                    })
                    .ok();
                }
            }

            // Block the main thread until the helper exits. When the user
            // closes the winit window, the helper's event loop terminates,
            // the helper's process exits, and `child.wait()` returns.
            let status = loop {
                if let Some(status) = child
                    .try_wait()
                    .map_err(|e| FerrumError::BootstrapError(format!("Helper wait failed: {e}")))?
                {
                    break status;
                }
                if self.core.shutdown_requested() {
                    dispatch_before_exit(
                        &self.core,
                        if self.core.relaunch_requested() {
                            "relaunch"
                        } else {
                            "quit"
                        },
                    )?;
                    dispatch_app_shutdown(&self.core)?;
                    break child.wait().map_err(|e| {
                        FerrumError::BootstrapError(format!("Helper wait failed: {e}"))
                    })?;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            };
            watchdog_stop.store(true, std::sync::atomic::Ordering::Release);
            let exit_code = status.code().unwrap_or(1);
            unregister_app_node(&self.core)?;

            let payload = ferrum_ipc_protocol::messages::HelperExitedPayload {
                helper_type: "app".to_string(),
                pid: child.id(),
                exit_code: Some(exit_code),
            };
            let payload_bytes = serde_json::to_vec(&payload).unwrap_or_default();
            let msg_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                ferrum_ipc_protocol::messages::MessageType::HelperExited,
                0,
                0,
                0,
                payload_bytes.len() as u32,
            );
            let router_clone = std::sync::Arc::clone(&self.core.router());
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let _ = router_clone
                        .dispatch_packet(
                            ferrum_core::ipc::ProcessIdentity::Main,
                            &msg_header,
                            &payload_bytes,
                        )
                        .await;
                });
            });

            if status.success() {
                break;
            }

            dispatch_helper_lifecycle_event(
                &self.core,
                ProcessEventKind::HelperCrashed,
                child.id(),
            );
            crashed_helper_pid = Some(child.id());

            eprintln!("[Main] Helper exited with non-zero status: {status:?}");

            let exhausted = !helper_restart.enabled || attempts >= helper_restart.max_attempts;
            if exhausted {
                dispatch_helper_recovery_exhausted_event(
                    &self.core,
                    attempts,
                    helper_restart.max_attempts,
                    child.id(),
                );
                self.core.trigger_shutdown();
                return Err(FerrumError::AppHelperCrashed {
                    attempts,
                    exit_code: status.code(),
                });
            }

            attempts += 1;
            let backoff = restart_backoff_ms(helper_restart.backoff_ms, attempts);
            eprintln!(
                "[Main] App helper crashed, restarting in {}ms (attempt {})",
                backoff, attempts
            );
            std::thread::sleep(std::time::Duration::from_millis(backoff));
        }

        // Tear down the core so the run_loop task exits cleanly.
        if let Some(args) = self.core.take_relaunch_request() {
            spawn_replacement_process(args)?;
        }
        self.core.trigger_shutdown();
        Ok(())
    }

    /// Locate the `ferrum-helper` binary. The path is either set
    /// explicitly via `AppBuilder::helper_binary_path` or discovered
    /// relative to the current executable (production layout) and the
    /// workspace (dev layout).
    ///
    /// In dev mode (`CARGO_MANIFEST_DIR` is set by `cargo run`), if the
    /// helper binary does not yet exist, it is compiled automatically via
    /// a one-shot `cargo build -p ferrum-helper` call. This is safe here
    /// because by the time `App::run()` executes, the outer Cargo process
    /// has already finished its own build and released the build-directory
    /// file lock — so the nested Cargo invocation never deadlocks.
    fn locate_helper_binary(&self) -> PathBuf {
        if let Some(p) = self.helper_binary_path.clone() {
            return p;
        }

        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
        let exe_dir = exe_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));

        let helper_name = if cfg!(windows) {
            "ferrum-helper.exe"
        } else {
            "ferrum-helper"
        };

        // 1. Production layout: helper sits next to the main exe
        let next_to_exe = exe_dir.join(helper_name);
        if next_to_exe.exists() {
            return next_to_exe;
        }

        // 2. Linux/macOS bin/ layout
        let in_bin = exe_dir.join("bin").join(helper_name);
        if in_bin.exists() {
            return in_bin;
        }

        // 3. macOS Frameworks layout (../Frameworks/)
        let in_macos_frameworks = exe_dir.join("../Frameworks").join(helper_name);
        if in_macos_frameworks.exists() {
            return in_macos_frameworks;
        }

        // 4. Dev layout: look in target/debug/ or target/release/
        // CARGO_MANIFEST_DIR is only set when launched via `cargo run`.
        if let Ok(cargo_dir) = std::env::var("CARGO_MANIFEST_DIR") {
            // cargo_dir = .../crates/ferrum-api  →  pop twice → workspace root
            let mut workspace = PathBuf::from(&cargo_dir);
            workspace.pop();
            workspace.pop();

            let profile = if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            };
            let dev_path = workspace.join("target").join(profile).join(helper_name);

            if !dev_path.exists() {
                // Binary not built yet — compile it now.
                tracing::info!(
                    "ferrum-helper not found at {:?}; building it now (first-run setup)…",
                    dev_path
                );

                let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
                let mut cmd = std::process::Command::new(&cargo);
                cmd.args(["build", "-p", "ferrum-helper"]);
                if profile == "release" {
                    cmd.arg("--release");
                }
                cmd.current_dir(&workspace);

                match cmd.status() {
                    Ok(s) if s.success() => {
                        tracing::info!("ferrum-helper built successfully.");
                    }
                    Ok(s) => {
                        tracing::warn!(
                            "cargo build -p ferrum-helper exited with {:?}; \
                             spawn will likely fail",
                            s.code()
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            "could not invoke cargo to build ferrum-helper: {e}; \
                             spawn will likely fail"
                        );
                    }
                }
            }

            if dev_path.exists() {
                return dev_path;
            }

            return dev_path;
        }

        // Fallback to next to exe if all fails (it will error later on spawn)
        next_to_exe
    }
}

fn acquire_single_instance_for_launch(
    bundle_id: &str,
    config: &ferrum_single_instance::DeepLinkConfig,
    argv: &[String],
) -> std::result::Result<
    ferrum_single_instance::InstanceStatus,
    ferrum_single_instance::SingleInstanceError,
> {
    let retry = std::env::var_os("FERRUMITE_RELAUNCH").is_some();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let status = ferrum_single_instance::acquire(bundle_id, config, argv, std::process::id())?;
        if !retry || matches!(status, ferrum_single_instance::InstanceStatus::Primary(_)) {
            return Ok(status);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn spawn_replacement_process(args: Vec<String>) -> Result<()> {
    let executable = std::env::current_exe()
        .map_err(|error| FerrumError::BootstrapError(format!("relaunch executable: {error}")))?;
    std::process::Command::new(executable)
        .args(args)
        .env("FERRUMITE_RELAUNCH", "1")
        .spawn()
        .map_err(|error| FerrumError::BootstrapError(format!("spawn relaunch: {error}")))?;
    Ok(())
}

fn restart_backoff_ms(base_ms: u64, attempt: u32) -> u64 {
    let shift = attempt.saturating_sub(1).min(63);
    base_ms.saturating_mul(1u64 << shift)
}

fn unregister_app_node(core: &Arc<FerrumEngineCore>) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            FerrumError::BootstrapError(format!("build app-helper cleanup runtime: {error}"))
        })?;
    runtime.block_on(core.router().unregister_node(ProcessIdentity::App));
    Ok(())
}

fn dispatch_helper_lifecycle_event(core: &Arc<FerrumEngineCore>, kind: ProcessEventKind, pid: u32) {
    let payload = ProcessEventPayload {
        kind,
        id: format!("app-helper:{pid}"),
        pid,
        data: Some(serde_json::json!({ "role": "app-helper" })),
    };
    dispatch_process_event(core, payload);
}

fn dispatch_helper_recovered_event(
    core: &Arc<FerrumEngineCore>,
    attempt: u32,
    previous_pid: u32,
    new_pid: u32,
    restored_windows: Vec<String>,
    configured_windows: Vec<String>,
    runtime_windows: Vec<String>,
) {
    let data = ferrum_ipc_protocol::messages::HelperRecoveredData {
        role: "app-helper".to_string(),
        attempt,
        previous_pid,
        new_pid,
        restored_windows,
        configured_windows,
        runtime_windows,
    };
    let payload = ProcessEventPayload {
        kind: ProcessEventKind::HelperRecovered,
        id: format!("app-helper:{new_pid}"),
        pid: new_pid,
        data: serde_json::to_value(data).ok(),
    };
    dispatch_process_event(core, payload);
}

fn dispatch_helper_recovery_exhausted_event(
    core: &Arc<FerrumEngineCore>,
    attempts: u32,
    max_attempts: u32,
    previous_pid: u32,
) {
    let payload = ProcessEventPayload {
        kind: ProcessEventKind::HelperRecoveryExhausted,
        id: format!("app-helper:{previous_pid}"),
        pid: previous_pid,
        data: Some(serde_json::json!({
            "role": "app-helper",
            "attempts": attempts,
            "max_attempts": max_attempts,
        })),
    };
    dispatch_process_event(core, payload);
}

fn dispatch_process_event(core: &Arc<FerrumEngineCore>, payload: ProcessEventPayload) {
    let Ok(payload_bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let header = MessageHeader::new(
        MessageType::ProcessEvent,
        0,
        0,
        0,
        payload_bytes.len() as u32,
    );
    let router = core.router();
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let _ =
            runtime.block_on(router.dispatch_packet(ProcessIdentity::App, &header, &payload_bytes));
    });
}

fn dispatch_app_shutdown(core: &Arc<FerrumEngineCore>) -> Result<()> {
    let header = MessageHeader::new(MessageType::Shutdown, 0, 0, 0, 0);
    let router = core.router();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| FerrumError::BootstrapError(error.to_string()))?;
    runtime
        .block_on(router.dispatch_packet(ProcessIdentity::App, &header, &[]))
        .map_err(|error| FerrumError::BootstrapError(format!("{error:?}")))
}

fn dispatch_before_exit(core: &Arc<FerrumEngineCore>, reason: &str) -> Result<()> {
    let payload = ferrum_ipc_protocol::messages::BeforeExitPayload {
        reason: reason.to_string(),
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|error| FerrumError::BootstrapError(error.to_string()))?;
    let header = MessageHeader::new(MessageType::BeforeExit, 0, 0, 0, bytes.len() as u32);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| FerrumError::BootstrapError(error.to_string()))?;
    runtime
        .block_on(
            core.router()
                .dispatch_packet(ProcessIdentity::App, &header, &bytes),
        )
        .map_err(|error| FerrumError::BootstrapError(format!("{error:?}")))?;
    std::thread::sleep(std::time::Duration::from_millis(25));
    Ok(())
}

fn resolve_serve_dir_for_helper(serve_dir: &str) -> Result<std::path::PathBuf> {
    let path = std::path::PathBuf::from(serve_dir);
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map_err(|error| FerrumError::BootstrapError(error.to_string()))?
            .join(path)
    };
    path.canonicalize().map_err(|error| {
        FerrumError::BootstrapError(format!(
            "asset directory {} is unavailable: {error}",
            path.display()
        ))
    })
}

/// P-15: decide whether the runtime should serve assets via the
/// `ferrum://` Servo protocol (no open localhost port) or fall back to
/// the legacy localhost-HTTP asset server.
///
/// Rules (highest priority first):
///   1. `FERRUM_DEV=1` → always HTTP (dev mode is whatever the user
///      points at via `dev_server` / `FERRUM_DEV_SERVER`).
///   2. A `dev_server` URL is configured → always HTTP (Vite HMR /
///      any external dev proxy).
///   3. `build.asset_protocol == Some("ferrum")` → `ferrum://`.
///   4. `build.asset_protocol == Some("http")` → HTTP (explicit opt-out
///      from the production default).
///   5. `build.asset_protocol == None` → HTTP (legacy behaviour; only
///      seen in configs authored before P-15).
fn should_use_ferrum_protocol(
    build_config: &ferrum_core::host::config::BuildConfig,
    dev_server: Option<&str>,
    dev_mode: bool,
) -> bool {
    if dev_mode {
        return false;
    }
    if dev_server.is_some() {
        return false;
    }
    match build_config.asset_protocol.as_deref() {
        Some("ferrum") => true,
        Some("http") => false,
        Some(_) => {
            // Unknown value — fall back to the historical
            // Some("ferrum") check so we don't silently flip
            // production traffic to HTTP for a typo.
            false
        }
        None => false,
    }
}

/// Dispatch a `WindowCommand` IPC packet from Main's router to the
/// helper process. The helper owns the actual winit Window.
fn dispatch_window_command(
    router: &Arc<ferrum_core::ipc::FerrumIpcRouter>,
    label: &str,
    command: &str,
    args: serde_json::Value,
) {
    let payload_struct = WindowCommandPayload {
        window_label: label.to_string(),
        command: command.to_string(),
        args,
    };
    let payload = match serde_json::to_vec(&payload_struct) {
        Ok(p) => p,
        Err(_) => return,
    };
    let header = MessageHeader::new(MessageType::WindowCommand, 0, 0, 0, payload.len() as u32);

    let router_clone = router.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Failed to build local tokio runtime for window command");
        rt.block_on(async move {
            let _ = router_clone
                .dispatch_packet(ProcessIdentity::App, &header, &payload)
                .await;
        });
    });
}

/// Dispatch a `WindowCreate` IPC packet from Main's router to the
/// helper process. The helper constructs the winit `Window` and
/// Servo `WebView` on its event-loop thread. Resolves the asset
/// server URL from `config.html_path` if present.
fn dispatch_window_create_blocking(
    core: &Arc<FerrumEngineCore>,
    config: WindowConfig,
    runtime_window: bool,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            FerrumError::BootstrapError(format!("build window-create runtime: {error}"))
        })?;
    runtime.block_on(dispatch_window_create_checked(core, config, runtime_window))
}

fn wait_for_window_creation_acknowledgements(
    core: &FerrumEngineCore,
    labels: &[String],
) -> Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if labels
            .iter()
            .all(|label| core.window_creation_acknowledged(label))
        {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let missing: Vec<_> = labels
        .iter()
        .filter(|label| !core.window_creation_acknowledged(label))
        .cloned()
        .collect();
    Err(FerrumError::BootstrapError(format!(
        "window creation acknowledgement timed out: {}",
        missing.join(", ")
    )))
}

async fn dispatch_window_create_checked(
    core: &FerrumEngineCore,
    config: WindowConfig,
    runtime_window: bool,
) -> Result<()> {
    let url = config
        .html_path
        .as_deref()
        .map(|path| crate::asset_server::resolve_window_url(path).to_string());
    let payload = serde_json::to_vec(&WindowCreatePayload {
        config,
        url,
        runtime: runtime_window,
    })
    .map_err(|error| FerrumError::BootstrapError(format!("serialize window create: {error}")))?;
    let header = MessageHeader::new(MessageType::WindowCreate, 0, 0, 0, payload.len() as u32);
    core.router()
        .dispatch_packet(ProcessIdentity::App, &header, &payload)
        .await
        .map_err(|error| FerrumError::BootstrapError(format!("dispatch window create: {error:?}")))
}

/// Resolve a `window:create` JS invoke payload against the three-layer
/// priority cascade documented in `docs/window_api.md`:
///
/// 1. JS args (highest priority)
/// 2. Matching entry in `ferrum.config.json` `windows[]` array by label
/// 3. Defaults (lowest priority)
fn resolve_window_create_config(
    core: &FerrumEngineCore,
    js_args: serde_json::Value,
) -> WindowConfig {
    // Start from defaults.
    let mut config = WindowConfig {
        label: "main".to_string(),
        ..WindowConfig::default()
    };

    // Layer 2: matching entry in windows[] config.
    if let Some(js_label) = js_args.get("label").and_then(|v| v.as_str())
        && let Some(matching) = core.config().windows.iter().find(|w| w.label == js_label)
    {
        config = matching.clone();
    }

    // Layer 1: JS args override everything.
    if let Some(label) = js_args.get("label").and_then(|v| v.as_str()) {
        config.label = label.to_string();
    }
    if let Some(title) = js_args.get("title").and_then(|v| v.as_str()) {
        config.title = title.to_string();
    }
    if let Some(width) = js_args.get("width").and_then(|v| v.as_f64()) {
        config.width = width;
    }
    if let Some(height) = js_args.get("height").and_then(|v| v.as_f64()) {
        config.height = height;
    }
    if let Some(resizable) = js_args.get("resizable").and_then(|v| v.as_bool()) {
        config.resizable = resizable;
    }
    if let Some(visible) = js_args.get("visible").and_then(|v| v.as_bool()) {
        config.visible = visible;
    }
    if let Some(decorations) = js_args
        .get("decorations")
        .or_else(|| js_args.get("decoration"))
        .and_then(|v| v.as_bool())
    {
        config.decorations = decorations;
    }
    if let Some(transparent) = js_args.get("transparent").and_then(|v| v.as_bool()) {
        config.transparent = transparent;
    }
    if let Some(fullscreen) = js_args.get("fullscreen").and_then(|v| v.as_bool()) {
        config.fullscreen = fullscreen;
    }
    if let Some(html_path) = js_args.get("html_path").and_then(|v| v.as_str()) {
        config.html_path = Some(html_path.to_string());
    }
    if let Some(x) = js_args.get("x").and_then(|v| v.as_f64()) {
        config.x = Some(x);
    }
    if let Some(y) = js_args.get("y").and_then(|v| v.as_f64()) {
        config.y = Some(y);
    }
    if let Some(maximized) = js_args.get("maximized").and_then(|v| v.as_bool()) {
        config.maximized = Some(maximized);
    }
    if let Some(remember_state) = js_args
        .get("remember_state")
        .or_else(|| js_args.get("rememberState"))
        .and_then(|v| v.as_bool())
    {
        config.remember_state = remember_state;
    }
    config
}

/// Build a `WindowConfig` from the user's `AppBuilder` fields plus
/// the `ferrum.config.json` defaults. Used for the very first window.
fn build_first_window_config(
    builder: &WindowBuilder,
    html_path: Option<&PathBuf>,
    cfg: &ferrum_core::host::config::FerrumConfig,
) -> WindowConfig {
    let default = cfg.window.clone();
    let html_str = html_path
        .and_then(|p| p.to_str().map(|s| s.to_string()))
        .or(default.html_path.clone())
        .or(Some("index.html".to_string()));

    let from_config = cfg.windows.first();
    WindowConfig {
        label: if builder.get_label() == "main" {
            from_config.map_or_else(
                || builder.get_label().to_string(),
                |window| window.label.clone(),
            )
        } else {
            builder.get_label().to_string()
        },
        title: if builder.get_title() == "Ferrumite App" {
            from_config.map_or_else(
                || builder.get_title().to_string(),
                |window| window.title.clone(),
            )
        } else {
            builder.get_title().to_string()
        },
        width: if (builder.get_width() - 800.0).abs() < f64::EPSILON {
            from_config.map_or(builder.get_width(), |window| window.width)
        } else {
            builder.get_width()
        },
        height: if (builder.get_height() - 600.0).abs() < f64::EPSILON {
            from_config.map_or(builder.get_height(), |window| window.height)
        } else {
            builder.get_height()
        },
        resizable: builder.is_resizable(),
        visible: default.visible,
        decorations: default.decorations,
        transparent: default.transparent,
        fullscreen: default.fullscreen,
        html_path: html_str,
        vibrancy: default.vibrancy.clone(),
        x: default.x,
        y: default.y,
        maximized: default.maximized,
        remember_state: default.remember_state,
    }
}

/// P-21: boot the plugin mesh.
///
/// Spawns `ferrum-helper --type=plugin-broker`, registers it on the
/// router as `ProcessIdentity::PluginBroker`, then dispatches a
/// `MessageType::PluginSpawn` per `PluginInstanceConfig`. The broker
/// in turn spawns one `ferrum-helper --type=plugin-worker` per
/// instance and replies with `PluginSpawned { plugin_id, pid }`.
///
/// Errors are surfaced via `String` so the caller can log and
/// continue. A failure here MUST NOT block the App window — the
/// framework degrades gracefully to "App only" when the plugin mesh
/// can't come up (e.g. the wasm path doesn't exist on disk yet, or
/// the user hasn't built a wasm32-wasip1 artifact).
struct SpawnedMesh {
    broker_pid: Option<u32>,
    workers: Vec<(String, Option<u32>)>,
}

fn spawn_plugin_broker_and_instances(
    helper_binary_path: &str,
    core: &Arc<FerrumEngineCore>,
) -> Result<SpawnedMesh> {
    spawn_plugin_broker_and_instances_with_attempts(helper_binary_path, core, 0)
}

fn spawn_plugin_broker_and_instances_with_attempts(
    helper_binary_path: &str,
    core: &Arc<FerrumEngineCore>,
    attempts: u32,
) -> Result<SpawnedMesh> {
    use crate::error::FerrumError;
    use ferrum_core::ipc::{FerrumIpcRouter, ProcessIdentity};
    use ferrum_ipc_protocol::codec::serialize_header;
    use ferrum_ipc_protocol::messages::{
        MessageHeader, MessageType, PluginSpawnPayload, PluginSpawnedPayload,
    };
    use std::process::{Command, Stdio};

    let config = core.config();
    let instances: Vec<_> = config.plugins.instances.to_vec();

    // 1. Spawn the broker via the same handshake shape as the App
    //    helper (create_bootstrap_link + child handshake + parent
    //    channel + register_node + listener thread).
    let (server_name, server) = FerrumIpcRouter::create_bootstrap_link()
        .map_err(|e| FerrumError::BootstrapError(format!("broker bootstrap link: {e:?}")))?;

    let mut child = Command::new(helper_binary_path)
        .arg("--type=plugin-broker")
        .arg(format!("--bootstrap-channel={}", server_name))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            FerrumError::BootstrapError(format!("spawn ferrum-helper --type=plugin-broker: {e}"))
        })?;
    let broker_pid = child.id();

    // stdout/stderr forwarding like the App helper.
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

    let handshake_thread = server.accept();
    let (_broker_rx, handshake) = handshake_thread
        .map_err(|e| FerrumError::BootstrapError(format!("broker handshake accept: {e:?}")))?;
    let broker_sender = handshake.sender;
    let broker_reply = handshake.reply_sender;
    let (parent_tx, parent_rx) = ipc_channel::ipc::channel::<Vec<u8>>()
        .map_err(|e| FerrumError::IpcError(format!("broker parent channel: {e:?}")))?;
    broker_reply
        .send(parent_tx)
        .map_err(|e| FerrumError::IpcError(format!("broker parent_tx send: {e:?}")))?;
    let incoming_tx_for_broker = core.router().get_incoming_tx();
    std::thread::spawn(move || {
        while let Ok(packet) = parent_rx.recv() {
            if incoming_tx_for_broker
                .blocking_send((ProcessIdentity::PluginBroker, packet))
                .is_err()
            {
                break;
            }
        }
    });

    // Register the broker on a fresh local runtime. The
    // `register_node` is async; we synchronously wait so the
    // subsequent `PluginSpawn` dispatches don't race.
    let router_clone = Arc::clone(&core.router());
    let broker_sender_clone = broker_sender.clone();
    let handle = std::thread::Builder::new()
        .name("plugin-broker-register".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build local tokio runtime for broker register");
            rt.block_on(async move {
                let _ = router_clone
                    .register_node(ProcessIdentity::PluginBroker, broker_sender_clone)
                    .await;
            });
        })
        .expect("Failed to spawn plugin-broker-register thread");
    let _ = handle.join();

    // Spawn a reaper thread to supervise the broker.
    let core_for_reaper = Arc::clone(core);
    let helper_path_for_reaper = helper_binary_path.to_string();
    std::thread::spawn(move || {
        let status = child.wait();
        let exit_code = status.map(|s| s.code().unwrap_or(1)).unwrap_or(1);

        let payload = ferrum_ipc_protocol::messages::HelperExitedPayload {
            helper_type: "plugin-broker".to_string(),
            pid: child.id(),
            exit_code: Some(exit_code),
        };
        let payload_bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let msg_header = MessageHeader::new(
            MessageType::HelperExited,
            0,
            0,
            0,
            payload_bytes.len() as u32,
        );
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let router_clone = Arc::clone(&core_for_reaper.router());
        rt.block_on(async move {
            let _ = router_clone
                .dispatch_packet(ProcessIdentity::Main, &msg_header, &payload_bytes)
                .await;
        });

        let helper_restart = core_for_reaper.config().app.helper_restart.clone();
        if exit_code != 0 && helper_restart.enabled && attempts < helper_restart.max_attempts {
            let next_attempts = attempts + 1;
            let backoff = helper_restart.backoff_ms * (1 << attempts);
            eprintln!(
                "[Main] Broker crashed, restarting in {}ms (attempt {})",
                backoff, next_attempts
            );
            std::thread::sleep(std::time::Duration::from_millis(backoff));

            if let Ok(_spawned) = spawn_plugin_broker_and_instances_with_attempts(
                &helper_path_for_reaper,
                &core_for_reaper,
                next_attempts,
            ) {
                // The broker will send PluginSpawned packets which run_loop will handle.
            }
        } else if exit_code != 0 {
            eprintln!("[Main] Broker exceeded max restart attempts.");
        }
    });

    // 2. For each configured instance, build a `PluginSpawn`
    //    payload and dispatch it to the broker. Skipped silently if
    //    the wasm path doesn't exist on disk (so an unbuilt
    //    artifact doesn't break the rest of the boot).
    let mut spawned_workers: Vec<(String, Option<u32>)> = Vec::new();
    for inst in instances {
        let path = std::path::PathBuf::from(&inst.path);
        if !path.exists() {
            if core.config().plugins.strict {
                return Err(FerrumError::BootstrapError(format!(
                    "plugin '{}' wasm path '{}' does not exist (required by strict plugin mode)",
                    inst.id,
                    path.display()
                )));
            }
            eprintln!(
                "[Main] plugin '{}': wasm path '{}' does not exist; skipping",
                inst.id,
                path.display()
            );
            spawned_workers.push((inst.id.clone(), None));
            continue;
        }
        let token = uuid::Uuid::new_v4().as_u128() as u64;
        // P-37: build the per-plugin token bitmask from the structured
        // `permissions` manifest. The mask only proves the plugin
        // was *granted* a capability class; the allow/deny scopes
        // (paths, URL+method) live in the manifest file the worker
        // reads on boot.
        let identifiers: Vec<String> = inst
            .permissions
            .iter()
            .map(|spec| spec.identifier.clone())
            .collect();
        let mask = inst.capability_mask();
        core.enforcer().register_plugin_token(token, mask);

        // P-37: write the per-plugin manifest JSON to a uniquely-named
        // temp file so the worker can read it at boot. The path is
        // passed through `PluginSpawnPayload.manifest_path`; the
        // worker unlinks it on startup so secrets don't linger.
        let manifest_path = match write_plugin_manifest_to_tempfile(&inst) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!(
                    "[Main] plugin '{}': failed to write manifest temp file: {e}; spawning with NO permissions (default deny)",
                    inst.id
                );
                None
            }
        };

        let payload = PluginSpawnPayload {
            plugin_id: inst.id.clone(),
            wasm_path: inst.path.clone(),
            manifest_path,
            permissions: identifiers,
            token,
        };
        let payload_bytes = serde_json::to_vec(&payload)
            .map_err(|e| FerrumError::IpcError(format!("serialise PluginSpawn: {e}")))?;
        let header = MessageHeader::new(
            MessageType::PluginSpawn,
            0,
            0,
            0,
            payload_bytes.len() as u32,
        );
        let mut framed = serialize_header(&header).to_vec();
        framed.extend_from_slice(&payload_bytes);

        // Dispatch via a transient runtime. PluginSpawn is
        // fire-and-forget today; the broker's reply (PluginSpawned)
        // arrives later on the broker listener thread and is logged
        // by the existing Main-side run_loop (a PluginSpawned arm
        // would be a small follow-up).
        let router_for_spawn = Arc::clone(&core.router());
        let inst_id_for_thread = inst.id.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build local tokio runtime for PluginSpawn");
            rt.block_on(async move {
                if let Err(e) = router_for_spawn
                    .dispatch_packet(ProcessIdentity::PluginBroker, &header, &payload_bytes)
                    .await
                {
                    eprintln!(
                        "[Main] PluginSpawn dispatch for '{}' failed: {e:?}",
                        inst_id_for_thread
                    );
                }
            });
        });
        spawned_workers.push((inst.id.clone(), None));
    }
    // Suppress unused-import warning when no instances actually
    // spawn (the payload struct is still constructed above).
    let _ = PluginSpawnedPayload {
        plugin_id: String::new(),
        pid: 0,
    };

    Ok(SpawnedMesh {
        broker_pid: Some(broker_pid),
        workers: spawned_workers,
    })
}

/// P-37: write a plugin instance's structured permissions manifest to
/// a fresh temp file in the OS temp directory and return its path.
///
/// The file is JSON-encoded [`PermissionsConfig`] containing *only*
/// the rules declared on this plugin instance (no implicit
/// inheritance from the app-level config). The plugin worker reads
/// this file at boot to build its in-process capability enforcer,
/// then unlinks it.
///
/// Cross-platform: uses [`std::env::temp_dir`] (resolved by the OS)
/// and a UUID-based filename so concurrent spawns can't collide.
fn write_plugin_manifest_to_tempfile(
    inst: &ferrum_core::host::config::PluginInstanceConfig,
) -> std::result::Result<String, String> {
    use ferrum_core::host::config::{PermissionRule, PermissionsConfig};
    let manifest = PermissionsConfig {
        rules: inst
            .permissions
            .iter()
            .map(|spec| PermissionRule {
                identifier: spec.identifier.clone(),
                allow: spec.allow.clone(),
                deny: spec.deny.clone(),
            })
            .collect(),
        bindings: Vec::new(),
    };
    let bytes = serde_json::to_vec(&manifest)
        .map_err(|e| format!("serialise manifest for '{}': {e}", inst.id))?;
    let dir = std::env::temp_dir();
    let filename = format!(
        "ferrumite-plugin-{}-{}.manifest.json",
        inst.id,
        uuid::Uuid::new_v4()
    );
    let path = dir.join(filename);
    std::fs::write(&path, bytes)
        .map_err(|e| format!("write manifest file '{}': {e}", path.display()))?;
    Ok(path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_core::host::config::{BuildConfig, FerrumConfig};

    /// Tests in this module that mutate process-global env vars
    /// (`FERRUM_DEV`) take this lock so cargo's default parallel
    /// `#[test]` execution doesn't race the override into a
    /// sibling test. `OnceLock<Mutex>` is enough — the value is
    /// initialised on first use and never replaced.

    #[test]
    fn resolve_window_create_priority_cascade_js_overrides_config() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();

        let cfg = FerrumConfig {
            windows: vec![WindowConfig {
                label: "settings".into(),
                title: "Settings from config".into(),
                width: 600.0,
                height: 450.0,
                resizable: false,
                visible: true,
                decorations: true,
                transparent: false,
                fullscreen: false,
                html_path: Some("settings.html".into()),
                vibrancy: None,
                ..Default::default()
            }],
            ..Default::default()
        };

        let core = FerrumEngineCore::bootstrap_for_test(cfg);

        let js_args = serde_json::json!({
            "label": "settings",
            "title": "Settings from JS",
        });

        let config = resolve_window_create_config(&core, js_args);
        // JS title wins.
        assert_eq!(config.title, "Settings from JS");
        // Non-overridden fields come from config.
        assert_eq!(config.width, 600.0);
        assert_eq!(config.html_path.as_deref(), Some("settings.html"));
    }

    #[test]
    fn resolve_window_create_falls_back_to_defaults() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();

        let core = FerrumEngineCore::bootstrap_for_test(FerrumConfig::default());
        let js_args = serde_json::json!({});
        let config = resolve_window_create_config(&core, js_args);
        assert_eq!(config.label, "main");
        assert_eq!(config.title, "Ferrumite App");
    }

    /// P-16 smoke test: the JS shim string injected into every WebView
    /// exposes `window.ferrum.splashscreen.close(label)` and that
    /// helper invokes the `splashscreen:close` Rust command with
    /// `label` defaulting to `"splash"`. We assert on the literal shim
    /// source so the test stays a pure string check — no runtime
    /// window setup required. (The full end-to-end "splash → main →
    /// splash.destroy" flow needs a real WebView and is covered by the
    /// manual verification step in `architecture.md` P-16.)
    #[test]
    fn splashscreen_close_shim_is_present() {
        let body = include_str!("../../../packages/api/shim.js");

        assert!(
            body.contains("splashscreen:"),
            "INJECTED_SHIM should expose a splashscreen namespace"
        );
        assert!(
            body.contains("close: function(label)") || body.contains("close: function (label)"),
            "splashscreen.close should accept an optional label argument"
        );
        assert!(
            body.contains("'splashscreen:close'"),
            "splashscreen.close should invoke the splashscreen:close Rust command"
        );
        assert!(
            body.contains("label || 'splash'"),
            "splashscreen.close should default the label to 'splash'"
        );
    }

    #[tokio::test]
    async fn test_locate_helper_override() {
        let core =
            std::sync::Arc::new(FerrumEngineCore::bootstrap_for_test(FerrumConfig::default()));
        let app = App {
            core,
            window_builder: crate::window::WindowBuilder::new(),
            html_path: None,
            preloaded_css: vec![],
            shortcut_manager: crate::shortcut::ShortcutManager::new(),
            registry: crate::window::WindowRegistry::new(),
            helper_binary_path: Some(std::path::PathBuf::from("/fake/path/ferrum-helper")),
        };
        assert_eq!(
            app.locate_helper_binary(),
            std::path::PathBuf::from("/fake/path/ferrum-helper")
        );
    }

    // P-26: invoke error envelope.

    #[test]
    fn invoke_error_serializes_code_and_message() {
        let err = InvokeError::new(4001, "Permission denied: fs:read");
        let v: serde_json::Value = serde_json::to_value(&err).unwrap();
        assert_eq!(v["code"], 4001);
        assert_eq!(v["message"], "Permission denied: fs:read");
    }

    #[test]
    fn invoke_error_constructors() {
        assert_eq!(InvokeError::permission_denied("fs:write").code, 4001);
        assert_eq!(InvokeError::not_found("user").code, 4004);
        assert_eq!(InvokeError::invalid_payload("bad shape").code, 4000);
        // All three should round-trip through serde.
        for e in [
            InvokeError::permission_denied("fs:read"),
            InvokeError::not_found("window:foo"),
            InvokeError::invalid_payload("expected object"),
        ] {
            let s = serde_json::to_string(&e).unwrap();
            let back: InvokeError = serde_json::from_str(&s).unwrap();
            assert_eq!(back, e);
        }
    }

    #[test]
    fn into_invoke_response_for_unit_resolves_to_null() {
        // () must resolve the Promise with JSON null. Returning ()
        // from a handler is the documented "fire and forget" shape.
        let resp = ().into_response();
        assert!(resp.is_ok(), "unit must always resolve");
        assert_eq!(resp.unwrap(), serde_json::Value::Null);
    }

    #[test]
    fn into_invoke_response_invoke_error_envelope() {
        let handler_result: std::result::Result<(), InvokeError> =
            Err(InvokeError::permission_denied("fs:read"));
        let resp = handler_result.into_response();
        let err = resp.expect_err("Err(InvokeError) must reject the Promise");
        assert_eq!(err["code"], 4001);
        assert_eq!(err["message"], "Permission denied: fs:read");
    }

    #[test]
    fn into_invoke_response_legacy_string_err() {
        // Existing handlers that returned Err(String) keep working —
        // the Err side is serialized as a bare string under the legacy
        // envelope.
        let handler_result: std::result::Result<(), String> = Err("boom".into());
        let resp = handler_result.into_response();
        let err = resp.expect_err("Err(String) must reject");
        assert_eq!(err, serde_json::Value::String("boom".into()));
    }

    #[test]
    fn restart_backoff_is_exponential_and_saturating() {
        assert_eq!(restart_backoff_ms(1_000, 1), 1_000);
        assert_eq!(restart_backoff_ms(1_000, 2), 2_000);
        assert_eq!(restart_backoff_ms(u64::MAX, 2), u64::MAX);
        assert_eq!(restart_backoff_ms(1, u32::MAX), 1u64 << 63);
    }

    #[test]
    fn app_helper_crash_error_preserves_supervision_context() {
        let error = FerrumError::AppHelperCrashed {
            attempts: 5,
            exit_code: Some(101),
        };
        assert_eq!(
            error.to_string(),
            "app helper exited after 5 restart attempts (exit code: Some(101))"
        );
    }

    // P-15: asset protocol decision matrix.

    /// P-15: production default for `BuildConfig::asset_protocol` is
    /// `Some("ferrum")` — no open localhost port.
    #[test]
    fn build_config_default_uses_ferrum_protocol() {
        let cfg = BuildConfig::default();
        assert_eq!(cfg.asset_protocol.as_deref(), Some("ferrum"));
    }

    /// P-15: the decision helper picks `ferrum://` whenever the build
    /// config explicitly asks for it, regardless of dev_server.
    #[test]
    fn should_use_ferrum_protocol_explicit_ferrum() {
        let cfg = BuildConfig {
            asset_protocol: Some("ferrum".into()),
            ..Default::default()
        };
        assert!(should_use_ferrum_protocol(&cfg, None, false));
    }

    /// P-15: explicit `http` opts back into the localhost server.
    #[test]
    fn should_use_ferrum_protocol_explicit_http() {
        let cfg = BuildConfig {
            asset_protocol: Some("http".into()),
            ..BuildConfig::default()
        };
        assert!(!should_use_ferrum_protocol(&cfg, None, false));
    }

    /// P-15: legacy `None` falls back to HTTP (preserves behaviour of
    /// configs authored before the production default was flipped).
    #[test]
    fn should_use_ferrum_protocol_legacy_none_is_http() {
        let cfg = BuildConfig {
            asset_protocol: None,
            ..BuildConfig::default()
        };
        assert!(!should_use_ferrum_protocol(&cfg, None, false));
    }

    /// P-15: dev workflow wins regardless of the protocol setting —
    /// Vite/HMR users point `dev_server` at the bundler and we keep
    /// using the localhost HTTP path so HMR works.
    #[test]
    fn should_use_ferrum_protocol_dev_server_wins() {
        let cfg = BuildConfig::default(); // ferrum
        assert!(!should_use_ferrum_protocol(
            &cfg,
            Some("http://localhost:5173"),
            false
        ));
    }

    /// P-15: `FERRUM_DEV=1` is a kill switch — even a production
    /// build can be coerced into HTTP for local debugging.
    ///
    #[test]
    fn should_use_ferrum_protocol_dev_env_wins() {
        let cfg = BuildConfig::default();
        let result = should_use_ferrum_protocol(&cfg, None, true);
        assert!(
            !result,
            "FERRUM_DEV=1 must force HTTP regardless of build config"
        );
    }
}

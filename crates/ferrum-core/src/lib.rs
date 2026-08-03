// Inside /crates/ferrum-core/src/lib.rs

pub mod app_process;
pub mod commands;
pub mod ferrum_protocol;
pub mod fs_watcher;
pub mod glob;
pub mod host;
pub mod invoke_transport;
pub mod ipc;
pub mod menu;
pub mod plugin_host;
pub mod plugin_worker;
pub mod security_policy;
pub mod ssrf_guard;
pub mod window_state;

pub use ferrum_macro::ferrum_command as command;

// P-07: re-exports so external callers that previously imported
// `crate::register_*_commands` (or `crate::spawn_single_instance_forwarder`)
// keep working. The actual implementations now live in
// `crates/ferrum-core/src/commands/`.
pub use commands::app_lifecycle::register_app_lifecycle_commands;
pub use commands::config::{install_config_change_forwarder, register_config_commands};
pub use commands::font::register_font_commands;
pub use commands::fs::register_fs_commands;
pub use commands::http::register_http_commands;
pub use commands::menu_bridge::register_menu_bridge_commands;
pub use commands::os::{install_notification_event_forwarder, register_os_commands};
pub use commands::plugin::register_plugin_commands;
pub use commands::process::{install_process_event_forwarder, register_process_commands};
pub use commands::proxy::register_proxy_commands;
pub use commands::shell::register_shell_commands;
pub use commands::shm::register_shm_commands;
pub use commands::shortcut_bridge::register_shortcut_bridge_commands;
pub use commands::single_instance::{
    forward_cold_start_deep_links, spawn_single_instance_forwarder,
};
pub use commands::splash::register_splashscreen_commands;
pub use commands::tray_bridge::register_tray_bridge_commands;
pub use commands::updater::{
    check_for_update_on_launch, install_updater_progress_forwarder, publish_update_applied,
    publish_update_available, publish_update_progress, register_updater_commands,
    run_updater_download,
};
pub use commands::window::register_window_commands;

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use std::sync::Arc;
use tokio::sync::Notify;

/// Global Engine Framework Core Orchestrator running inside the Main process block.
///
/// In the production "Tauri model" architecture, Main is a pure daemon:
/// the OS window lives in a separate `ferrum-helper --type=app`
/// process, and the GPU compositing happens inside Servo's GL context
/// bound to that window. Main handles only the asset server, the
/// command router, the plugin broker supervisor, and the heartbeat
/// event loop. It does NOT touch winit, Servo, or surfman/EGL.
pub struct FerrumEngineCore {
    router: Arc<FerrumIpcRouter>,
    enforcer: Arc<CentralizedCapabilityEnforcer>,
    shutdown_notifier: Arc<Notify>,
    shutdown_requested: Arc<std::sync::atomic::AtomicBool>,
    relaunch_request: Arc<parking_lot::Mutex<Option<Vec<String>>>>,
    config: Arc<crate::host::config::FerrumConfig>,
    /// First-class, framework-managed process tracking. Every child
    /// process the app spawns (binaries, shell commands, plugin
    /// workers, helper subprocesses) flows through this registry so it
    /// can be enumerated, signaled, and tree-terminated on app quit.
    process_registry: Arc<ferrum_process_registry::ProcessRegistry>,
    /// Built-in proxy layer. Holds the active scope configs (call /
    /// window / app / global), the optional PAC script, and the shared
    /// [`ProxyClient`] used by the asset server and plugins for outbound
    /// HTTP. The static resolver itself is cheap to clone via `Arc` and
    /// is wrapped by `PacResolver` when a PAC script is installed.
    proxy_registry: Arc<ferrum_net::ProxyRegistry>,
    /// Persistent app configuration + OS-keyring-backed secrets. All
    /// reads/writes flow through here so JS and Rust code see the same
    /// view. Live-reload from disk is enabled by default.
    config_store: Arc<ferrum_config::ConfigStore>,
    /// Secret store. Namespaced by the app's reverse-DNS bundle id.
    secret_store: Arc<ferrum_config::SecretStore>,
    /// Native OS bridges: desktop notifications with action events,
    /// native file/folder/message dialogs, and clipboard text + RGBA
    /// image access. Every subsystem shares an explicit
    /// [`OsServiceConfig`] so limits/defaults stay application-owned.
    _os_services: Arc<ferrum_os::OsServices>,
    /// Shared-memory segment registry for zero-copy JS ↔ Rust bulk
    /// transfers. Lives on the Main process; the App process
    /// re-attaches by OS id, so only the id string crosses the IPC
    /// boundary.
    _shm_registry: Arc<ferrum_shm_bridge::ShmRegistry>,
    /// Primary-side single-instance handle. `None` when the OS-level
    /// lock could not be acquired (because another Ferrumite app
    /// instance owned it). When `Some`, the held `crossbeam_channel`
    /// receiver yields one [`SingleInstanceEvent`] per secondary
    /// invocation; a dedicated forwarder turns each into the
    /// appropriate IPC packet to the App process.
    single_instance: Option<ferrum_single_instance::Primary>,
    /// Auto-updater runtime state. Owns the manifest we've
    /// downloaded but not yet applied, the cancellation flag for
    /// in-flight downloads, and the staging directory path. Cloned
    /// cheaply via `Arc`.
    updater: Arc<ferrum_updater::UpdaterRuntime>,
    /// Live filesystem watchers keyed by uuid. Each entry holds a
    /// `notify::RecommendedWatcher` whose callback turns native
    /// filesystem events into `ferrum-fs-change` JS CustomEvents.
    /// See [`crate::fs_watcher`] for details.
    _fs_watchers: Arc<fs_watcher::FsWatcherRegistry>,
    /// Rollback registry handle, populated by `App::run` once the
    /// `<app_dir>/.rollbacks/state.json` file is open. `None` before
    /// that (and in test bootstraps that don't go through `App::run`).
    /// Wrapped in a `parking_lot::Mutex` and shared with the
    /// `app:mark-boot-good` invoke handler. P-20.
    rollback_registry: Arc<parking_lot::Mutex<Option<Arc<ferrum_updater::RollbackRegistry>>>>,
    plugin_workers: Arc<parking_lot::Mutex<std::collections::HashMap<String, u32>>>,
    /// P-03: per-helper kernel sandbox attestations. Keyed by
    /// helper_type (`"app"`, `"plugin-broker"`, `"plugin-worker"`).
    /// Updated when each helper sends its `SandboxAttestation` IPC
    /// packet after handshake. Empty until at least one helper has
    /// booted. Consumers must check `is_applied()` before claiming
    /// "kernel isolation" anywhere downstream.
    sandbox_attestations: Arc<
        parking_lot::Mutex<
            std::collections::HashMap<
                String,
                ferrum_ipc_protocol::messages::SandboxAttestationPayload,
            >,
        >,
    >,
    app_watchdog_pong: Arc<std::sync::atomic::AtomicU64>,
    runtime_windows: Arc<
        parking_lot::Mutex<
            std::collections::HashMap<String, ferrum_ipc_protocol::messages::WindowConfig>,
        >,
    >,
    window_creation_acknowledgements: Arc<parking_lot::Mutex<std::collections::HashSet<String>>>,
}

const MAX_RUNTIME_WINDOWS: usize = 32;

fn record_runtime_window(
    windows: &mut std::collections::HashMap<String, ferrum_ipc_protocol::messages::WindowConfig>,
    config: ferrum_ipc_protocol::messages::WindowConfig,
) -> bool {
    if config.label.is_empty() || config.label.len() > 128 {
        return false;
    }
    if windows.len() >= MAX_RUNTIME_WINDOWS && !windows.contains_key(&config.label) {
        return false;
    }
    windows.insert(config.label.clone(), config);
    true
}

impl FerrumEngineCore {
    /// Bootstraps the main-process state. The app process is spawned
    /// separately via `AppBuilder::app_process_mode` and the
    /// `ferrum-helper --type=app` binary; this function just
    /// initialises the in-process router + enforcer + config.
    pub fn bootstrap() -> Result<Self, Box<dyn std::error::Error>> {
        let router = Arc::new(FerrumIpcRouter::new());
        let config = Arc::new(crate::host::config::FerrumConfig::load());
        config.security.validate_engine_requirements()?;
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(
            config.permissions.clone(),
        ));
        let shutdown_notifier = Arc::new(Notify::new());
        let shutdown_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let relaunch_request = Arc::new(parking_lot::Mutex::new(None));
        let process_registry = Arc::new(ferrum_process_registry::ProcessRegistry::new());
        let proxy_registry = ferrum_net::ProxyRegistry::new();
        let config_store = ferrum_config::ConfigStore::new(config_file_dir());
        let _ = config_store.watch();
        let bundle_id =
            std::env::var("FERRUMITE_BUNDLE_ID").unwrap_or_else(|_| "com.ferrumite.app".into());
        let secret_store = ferrum_config::SecretStore::new(bundle_id);
        let os_services = Arc::new(ferrum_os::OsServices::from_env());
        let shm_registry = Arc::new(ferrum_shm_bridge::ShmRegistry::new());
        let app_dir = std::env::var_os("FERRUMITE_APP_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
            });
        let updater = Arc::new(ferrum_updater::UpdaterRuntime::new(app_dir));
        let updater_for_handlers = Arc::clone(&updater);
        let updater_config_for_handlers = config.updater.clone();
        let fs_watchers = fs_watcher::FsWatcherRegistry::new();
        let rollback_slot: Arc<parking_lot::Mutex<Option<Arc<ferrum_updater::RollbackRegistry>>>> =
            Arc::new(parking_lot::Mutex::new(None));
        let app_watchdog_pong = Arc::new(std::sync::atomic::AtomicU64::new(0));

        // Register `process:*` invoke commands on the router so JS
        // can spawn, list, get, kill, and tree-kill tracked
        // process.
        register_process_commands(&router, &process_registry, &enforcer);

        // Register `proxy:config` invoke command so JS (or Rust) can
        // install/clear proxy configs at any of the four scopes.
        register_proxy_commands(&router, &proxy_registry);

        // Register `config:*` and `secret:*` invoke commands so JS can
        // read/write persistent config + OS-keyring secrets.
        register_config_commands(&router, &config_store, &secret_store);
        install_config_change_forwarder(&router, &config_store);

        // Register `os:*` invoke commands so JS can drive native
        // notifications, dialogs, and the clipboard. The notification
        // event forwarder relays action invocations / closes as
        // `MessageType::NotificationEvent` packets to the App process.
        register_os_commands(&router, &os_services, &enforcer);
        install_notification_event_forwarder(&router, &os_services);
        register_shell_commands(&router, &os_services, &enforcer);

        // Register `shm:*` invoke commands so JS can allocate, write,
        // read, share, free, and attach to shared memory segments.
        register_shm_commands(&router, &shm_registry);

        // Install a listener that relays registry events to every
        // connected WebView via `MessageType::ProcessEvent` packets.
        // The App process's `dispatch_packet_to_webview` handles
        // translating these into JS `ferrum-process-event` events.
        install_process_event_forwarder(&router, &process_registry);

        // Register `updater:*` invoke commands and install the
        // progress-event forwarder that streams per-chunk download
        // events to the App process as `UpdateProgress` packets.
        register_updater_commands(
            &router,
            &updater_for_handlers,
            updater_config_for_handlers,
            Arc::clone(&process_registry),
        );
        install_updater_progress_forwarder(&router, &updater_for_handlers);

        // Register window commands
        register_window_commands(&router);

        // Register `splashscreen:close` invoke command (P-16).
        register_splashscreen_commands(&router);

        // Register `app:mark-boot-good` invoke command (P-20). The
        // rollback-registry slot starts empty; `App::run` populates
        // it after `RollbackRegistry::open(...)` succeeds.
        register_app_lifecycle_commands(
            &router,
            Arc::clone(&rollback_slot),
            Arc::clone(&shutdown_notifier),
            Arc::clone(&shutdown_requested),
            Arc::clone(&config),
            Arc::clone(&relaunch_request),
        );

        // Register `tray:init` / `tray:set-tooltip` invoke commands
        // (P-06). The actual `TrayIcon` lives in the App process; we
        // bridge by sending `WindowCommand` packets.
        register_tray_bridge_commands(&router);

        // Register `menu:set` invoke command (P-23). The actual application
        // menu lives in the App process; we bridge by sending `WindowCommand`.
        register_menu_bridge_commands(&router);

        register_shortcut_bridge_commands(&router, &enforcer);
        register_http_commands(&router, &enforcer, &proxy_registry);

        // Register `fs:watch` and `fs:unwatch` invoke commands and
        // wire the registry onto the engine core so the watcher
        // threads can call back into the router to dispatch
        // `ferrum-fs-change` events.
        register_fs_commands(&router, &fs_watchers, &enforcer);

        register_font_commands(&router);

        let plugin_workers = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        register_plugin_commands(
            &router,
            Arc::clone(&plugin_workers),
            Arc::clone(&os_services.dialogs),
            Arc::clone(&config),
            Arc::clone(&enforcer),
        );

        Ok(Self {
            router,
            enforcer,
            shutdown_notifier,
            shutdown_requested,
            relaunch_request,
            config,
            process_registry,
            proxy_registry,
            config_store,
            secret_store,
            _os_services: os_services,
            _shm_registry: shm_registry,
            single_instance: None,
            updater,
            _fs_watchers: fs_watchers,
            rollback_registry: Arc::clone(&rollback_slot),
            plugin_workers,
            sandbox_attestations: Arc::new(parking_lot::Mutex::new(
                std::collections::HashMap::new(),
            )),
            app_watchdog_pong,
            runtime_windows: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            window_creation_acknowledgements: Arc::new(parking_lot::Mutex::new(
                std::collections::HashSet::new(),
            )),
        })
    }

    /// Test-only constructor that bypasses filesystem config loading
    /// and uses the provided config directly. Used by unit tests in
    /// downstream crates (`ferrum-api`) that need a fully-formed
    /// `FerrumEngineCore` without writing a temporary `ferrum.config.json`.
    pub fn bootstrap_for_test(config: crate::host::config::FerrumConfig) -> Self {
        let router = Arc::new(FerrumIpcRouter::new());
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(
            config.permissions.clone(),
        ));
        let shutdown_notifier = Arc::new(Notify::new());
        let shutdown_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let relaunch_request = Arc::new(parking_lot::Mutex::new(None));
        let process_registry = Arc::new(ferrum_process_registry::ProcessRegistry::new());
        let proxy_registry = ferrum_net::ProxyRegistry::new();
        let config_store = ferrum_config::ConfigStore::new(
            std::env::temp_dir().join("ferrum_config_bootstrap_for_test"),
        );
        let secret_store = ferrum_config::SecretStore::new("com.ferrumite.test");
        let mut os_cfg = ferrum_os::OsServiceConfig::from_env();
        // Tighten the image cap for tests so a malformed payload can't
        // allocate multi-megabyte buffers during CI runs.
        os_cfg.max_clipboard_image_bytes = 1024;
        os_cfg.max_clipboard_image_pixels = 64 * 64;
        os_cfg.clipboard_image_byte_warning_threshold = 1024;
        let os_services = Arc::new(ferrum_os::OsServices::new(os_cfg));
        let shm_registry = Arc::new(ferrum_shm_bridge::ShmRegistry::new());
        // Tighten the SHM cap in tests so a malformed payload can't
        // allocate multi-megabyte buffers during CI runs.
        shm_registry.set_max_bytes(1024 * 1024);
        let app_dir = std::env::temp_dir().join("ferrum_updater_bootstrap_for_test");
        let updater = Arc::new(ferrum_updater::UpdaterRuntime::new(app_dir));
        let updater_for_handlers = Arc::clone(&updater);
        let updater_config_for_handlers = config.updater.clone();
        register_process_commands(&router, &process_registry, &enforcer);
        register_proxy_commands(&router, &proxy_registry);
        register_config_commands(&router, &config_store, &secret_store);
        register_os_commands(&router, &os_services, &enforcer);
        install_notification_event_forwarder(&router, &os_services);
        register_shell_commands(&router, &os_services, &enforcer);
        register_shm_commands(&router, &shm_registry);
        install_process_event_forwarder(&router, &process_registry);
        register_updater_commands(
            &router,
            &updater_for_handlers,
            updater_config_for_handlers,
            Arc::clone(&process_registry),
        );
        install_updater_progress_forwarder(&router, &updater_for_handlers);
        let fs_watchers = fs_watcher::FsWatcherRegistry::new();

        let plugin_workers = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        register_plugin_commands(
            &router,
            Arc::clone(&plugin_workers),
            Arc::clone(&os_services.dialogs),
            Arc::new(config.clone()),
            Arc::clone(&enforcer),
        );
        register_http_commands(&router, &enforcer, &proxy_registry);
        register_font_commands(&router);

        Self {
            router,
            enforcer,
            shutdown_notifier,
            shutdown_requested,
            relaunch_request,
            config: Arc::new(config),
            process_registry,
            proxy_registry,
            config_store,
            secret_store,
            _os_services: os_services,
            _shm_registry: shm_registry,
            single_instance: None,
            updater,
            _fs_watchers: fs_watchers,
            rollback_registry: Arc::new(parking_lot::Mutex::new(None)),
            plugin_workers,
            sandbox_attestations: Arc::new(parking_lot::Mutex::new(
                std::collections::HashMap::new(),
            )),
            app_watchdog_pong: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            runtime_windows: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            window_creation_acknowledgements: Arc::new(parking_lot::Mutex::new(
                std::collections::HashSet::new(),
            )),
        }
    }

    pub fn plugin_workers(
        &self,
    ) -> Arc<parking_lot::Mutex<std::collections::HashMap<String, u32>>> {
        Arc::clone(&self.plugin_workers)
    }

    pub fn record_app_watchdog_pong(&self, nonce: u64) {
        self.app_watchdog_pong
            .store(nonce, std::sync::atomic::Ordering::Release);
    }

    pub fn app_watchdog_pong(&self) -> u64 {
        self.app_watchdog_pong
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// P-03: store the most recent sandbox attestation for a helper.
    /// Called from the Main run loop when a `SandboxAttestation`
    /// packet arrives. Replaces any prior entry for the same
    /// helper_type (one App, one Broker, many Workers — keyed by
    /// helper_type alone because each helper type has its own
    /// profile and its own boot cycle).
    pub fn record_sandbox_attestation(
        &self,
        report: ferrum_ipc_protocol::messages::SandboxAttestationPayload,
    ) {
        self.sandbox_attestations
            .lock()
            .insert(report.helper_type.clone(), report);
    }

    /// P-03: read the most recent sandbox attestation for a given
    /// helper type, or `None` if that helper hasn't reported yet.
    pub fn sandbox_attestation(
        &self,
        helper_type: &str,
    ) -> Option<ferrum_ipc_protocol::messages::SandboxAttestationPayload> {
        self.sandbox_attestations.lock().get(helper_type).cloned()
    }

    /// P-03: convenience — returns `true` only when the App helper
    /// reported `outcome_kind == "applied"`. Use this everywhere
    /// the framework might be tempted to claim "kernel isolation".
    pub fn kernel_isolation_active(&self) -> bool {
        self.sandbox_attestation("app")
            .map(|a| a.outcome_kind == "applied")
            .unwrap_or(false)
    }

    /// Install the rollback registry handle after `App::run` has
    /// opened it. P-20.
    pub fn set_rollback_registry(&self, registry: Arc<ferrum_updater::RollbackRegistry>) {
        *self.rollback_registry.lock() = Some(registry);
    }

    /// Snapshot of the rollback registry (if installed). Returns
    /// `None` before `App::run` has run, or in test bootstraps.
    pub fn rollback_registry(&self) -> Option<Arc<ferrum_updater::RollbackRegistry>> {
        self.rollback_registry.lock().clone()
    }

    /// Shared handle to the rollback-registry slot. Used by
    /// `register_app_lifecycle_commands` to wire the
    /// `app:mark-boot-good` invoke handler without forcing `App::run`
    /// to hold an `Arc<FerrumEngineCore>`. P-20.
    pub fn rollback_registry_slot(
        &self,
    ) -> Arc<parking_lot::Mutex<Option<Arc<ferrum_updater::RollbackRegistry>>>> {
        Arc::clone(&self.rollback_registry)
    }

    /// Mark the current build as "boot is good". Idempotent. No-op
    /// when the rollback registry hasn't been installed (test
    /// bootstraps). P-20.
    pub fn mark_boot_good(&self) {
        if let Some(reg) = self.rollback_registry() {
            reg.mark_good();
        }
    }

    /// Runs the underlying asynchronous engine loop, keeping the
    /// process mesh active until an explicit termination event is
    /// triggered. Drives:
    ///   - the periodic heartbeat event broadcast (Main → app
    ///     process → WebView);
    ///   - the periodic zero-copy binary colour-pulse event broadcast;
    ///   - the routing of `InvokeCommand` / `CommandResponse` packets
    ///     between the app process and the plugin broker.
    pub async fn run_loop(&self) {
        println!("[Main Process] High-frequency framework event matrix active.");

        let router = Arc::clone(&self.router);
        let shutdown = Arc::clone(&self.shutdown_notifier);
        let runtime_windows = Arc::clone(&self.runtime_windows);
        let window_creation_acknowledgements = Arc::clone(&self.window_creation_acknowledgements);

        tokio::select! {
            _ = shutdown.notified() => {
                println!("[Main Process] Teardown intercept triggered. Purging node tracking queues...");
            }
            _ = async {
                while let Some((identity, packet)) = router.next_message().await {
                    let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
                    if packet.len() >= header_size
                        && let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
                            let payload = &packet[header_size..];

                            match header.msg_type {
                                ferrum_ipc_protocol::messages::MessageType::WatchdogPong => {
                                    if let Ok(pong) = serde_json::from_slice::<ferrum_ipc_protocol::messages::WatchdogPayload>(payload) {
                                        if identity == ProcessIdentity::App {
                                            self.record_app_watchdog_pong(pong.nonce);
                                        }
                                        println!("[Main] Watchdog pong from {:?}: nonce={}", identity, pong.nonce);
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::InvokeCommand => {
                                    if let Ok(req) = serde_json::from_slice::<ferrum_ipc_protocol::messages::CommandRequest>(payload) {
                                        if let Err(reason) = validate_command_caller(identity, &req) {
                                            let response_payload = serde_json::to_vec(&serde_json::json!({
                                                "err": format!("Invalid command caller: {reason}")
                                            })).unwrap_or_default();
                                            let response_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                header.sequence_id,
                                                0,
                                                0,
                                                response_payload.len() as u32,
                                            );
                                            let _ = router.dispatch_packet(
                                                identity,
                                                &response_header,
                                                &response_payload,
                                            ).await;
                                            continue;
                                        }
                                        if let Some(caller) = req.caller.as_ref()
                                            && !self.enforcer.verify_caller_permission(&req.name, caller)
                                        {
                                            let response_payload = serde_json::to_vec(&serde_json::json!({
                                                "err": format!(
                                                    "Permission denied for window '{}' at origin '{}': {}",
                                                    caller.window_label, caller.document_origin, req.name
                                                )
                                            })).unwrap_or_default();
                                            let response_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                header.sequence_id,
                                                0,
                                                0,
                                                response_payload.len() as u32,
                                            );
                                            let _ = router.dispatch_packet(
                                                identity,
                                                &response_header,
                                                &response_payload,
                                            ).await;
                                            continue;
                                        }
                                        let handler_opt = {
                                            let handlers = router.handlers.lock();
                                            handlers.get(&req.name).cloned()
                                        };

                                        if let Some(handler) = handler_opt {
                                            println!("[Main Process] Executing internal command handler for: {} with args: {:?}", req.name, req.args);
                                            let result = handler(req.args);
                                            let transport_val = match result {
                                                Ok(val) => serde_json::json!({ "ok": val }),
                                                Err(err) => serde_json::json!({ "err": err }),
                                            };
                                            let response_payload = serde_json::to_vec(&transport_val).unwrap_or_default();

                                            let response_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                header.sequence_id,
                                                0, 0,
                                                response_payload.len() as u32
                                            );

                                            // Send reply back to the originator
                                            // (app process or plugin broker).
                                            let _ = router.dispatch_packet(
                                                identity,
                                                &response_header,
                                                &response_payload,
                                            ).await;
                                        } else if req.name == "window:is_visible" || req.name == "window:is_maximized" || req.name == "window:is_minimized" || req.name == "window:get_position" || req.name == "window:get_size" {
                                            if !self.enforcer().verify_generic_permission(&req.name) {
                                                let err_envelope = serde_json::json!({
                                                    "err": format!("Permission denied: {}", req.name)
                                                });
                                                let err_bytes = serde_json::to_vec(&err_envelope).unwrap_or_default();
                                                let err_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                    ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                    header.sequence_id,
                                                    0, 0,
                                                    err_bytes.len() as u32,
                                                );
                                                let _ = router.dispatch_packet(
                                                    ProcessIdentity::App,
                                                    &err_header,
                                                    &err_bytes,
                                                ).await;
                                            } else {
                                                let label = req.args.get("label").and_then(|v| v.as_str()).unwrap_or("main").to_string();
                                                let internal_cmd = req.name.strip_prefix("window:").unwrap().to_string();
                                                let payload_struct = ferrum_ipc_protocol::messages::WindowCommandPayload {
                                                    window_label: label,
                                                    command: internal_cmd,
                                                    args: req.args,
                                                };
                                                let query_payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
                                                let query_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                    ferrum_ipc_protocol::messages::MessageType::WindowCommand,
                                                    header.sequence_id,
                                                    0, 0,
                                                    query_payload.len() as u32,
                                                );
                                                let _ = router.dispatch_packet(
                                                    ProcessIdentity::App,
                                                    &query_header,
                                                    &query_payload,
                                                ).await;
                                            }
                                        } else if req.name == "plugin.invoke" {
                                            // P-21: route to a plugin
                                            // worker. The JS-side contract is
                                            // `await window.ferrum.invoke(
                                            //   "plugin.invoke",
                                            //   { plugin_id, command, args }
                                            // )`. We build a bincode
                                            // `PluginWorkerExecPayload` (the
                                            // high-frequency inner-mesh codec)
                                            // and dispatch a `PluginWorkerExec`
                                            // packet to the broker with the
                                            // original `sequence_id` so the
                                            // eventual `PluginResponse` from
                                            // the worker correlates with the
                                            // JS Promise on the App side.
                                            let plugin_id = req.args.get("plugin_id")
                                                .and_then(|v| v.as_str())
                                                .map(|s| s.to_string());
                                            let command = req.args.get("command")
                                                .and_then(|v| v.as_str())
                                                .map(|s| s.to_string());
                                            let inner_args = req.args.get("args").cloned()
                                                .unwrap_or(serde_json::Value::Null);
                                            let inner_payload = serde_json::to_vec(&inner_args).unwrap_or_default();
                                            match (plugin_id, command) {
                                                (Some(plugin_id), Some(command)) => {
                                                    let exec = ferrum_ipc_protocol::messages::PluginWorkerExecPayload {
                                                        plugin_id,
                                                        command,
                                                        payload: inner_payload,
                                                        request_id: header.sequence_id as u64,
                                                    };
                                                    let exec_bytes = match bincode::serialize(&exec) {
                                                        Ok(b) => b,
                                                        Err(e) => {
                                                            eprintln!("[Main] plugin.invoke: bincode serialise failed: {e}");
                                                            let err_envelope = serde_json::json!({ "err": format!("plugin.invoke serialization failed: {e}") });
                                                            let err_bytes = serde_json::to_vec(&err_envelope).unwrap_or_default();
                                                            let err_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                                header.sequence_id,
                                                                0, 0,
                                                                err_bytes.len() as u32,
                                                            );
                                                            let _ = router.dispatch_packet(ProcessIdentity::App, &err_header, &err_bytes).await;
                                                            continue;
                                                        }
                                                    };
                                                    let exec_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                        ferrum_ipc_protocol::messages::MessageType::PluginWorkerExec,
                                                        header.sequence_id,
                                                        0, 0,
                                                        exec_bytes.len() as u32,
                                                    );
                                                    if let Err(e) = router.dispatch_packet(
                                                        ProcessIdentity::PluginBroker,
                                                        &exec_header,
                                                        &exec_bytes,
                                                    ).await {
                                                        eprintln!("[Main] plugin.invoke: broker dispatch failed: {e:?}");
                                                        let err_envelope = serde_json::json!({ "err": format!("plugin broker dispatch failed: {e:?}") });
                                                        let err_bytes = serde_json::to_vec(&err_envelope).unwrap_or_default();
                                                        let err_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                            ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                            header.sequence_id,
                                                            0, 0,
                                                            err_bytes.len() as u32,
                                                        );
                                                        let _ = router.dispatch_packet(ProcessIdentity::App, &err_header, &err_bytes).await;
                                                    }
                                                }
                                                _ => {
                                                    // Bad args shape; reply
                                                    // with an immediate error
                                                    // so the JS Promise
                                                    // rejects instead of
                                                    // hanging.
                                                    let err_envelope = serde_json::json!({
                                                        "err": "plugin.invoke requires {plugin_id, command, args}"
                                                    });
                                                    let err_bytes = serde_json::to_vec(&err_envelope)
                                                        .unwrap_or_default();
                                                    let err_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                        ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                        header.sequence_id,
                                                        0, 0,
                                                        err_bytes.len() as u32,
                                                    );
                                                    let _ = router.dispatch_packet(
                                                        ProcessIdentity::App,
                                                        &err_header,
                                                        &err_bytes,
                                                    ).await;
                                                }
                                            }
                                        } else {
                                            // Unknown command and not a plugin
                                            // invoke — respond with an error
                                            // envelope so the JS Promise
                                            // rejects (rather than hanging
                                            // forever) instead of silently
                                            // dropping the request.
                                            println!(
                                                "[Main Process] Command '{}' not found, no plugin delegation.",
                                                req.name
                                            );
                                            let err_envelope = serde_json::json!({
                                                "err": format!("unknown command: {}", req.name)
                                            });
                                            let err_bytes = serde_json::to_vec(&err_envelope)
                                                .unwrap_or_default();
                                            let err_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                header.sequence_id,
                                                0, 0,
                                                err_bytes.len() as u32,
                                            );
                                            let _ = router.dispatch_packet(
                                                ProcessIdentity::App,
                                                &err_header,
                                                &err_bytes,
                                            ).await;
                                        }
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::WindowQueryResult => {
                                    if let Ok(res) = serde_json::from_slice::<ferrum_ipc_protocol::messages::WindowQueryResultPayload>(payload) {
                                        let transport_val = serde_json::json!({ "ok": res.value });
                                        let response_payload = serde_json::to_vec(&transport_val).unwrap_or_default();
                                        let response_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                            ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                            header.sequence_id,
                                            0, 0,
                                            response_payload.len() as u32
                                        );
                                        let _ = router.dispatch_packet(
                                            ProcessIdentity::App,
                                            &response_header,
                                            &response_payload,
                                        ).await;
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::CommandResponse => {
                                    // Forward response from plugin broker
                                    // back to the originating process
                                    // (app process).
                                    let router_clone = Arc::clone(&router);
                                    let header_clone = header;
                                    let payload_vec = payload.to_vec();
                                    tokio::spawn(async move {
                                        let _ = router_clone.dispatch_packet(
                                            identity,
                                            &header_clone,
                                            &payload_vec
                                        ).await;
                                    });
                                }
                                ferrum_ipc_protocol::messages::MessageType::WindowEvent => {
                                    if let Ok(event) = serde_json::from_slice::<ferrum_ipc_protocol::messages::WindowEventPayload>(payload)
                                        && event.kind == ferrum_ipc_protocol::messages::WindowEventKind::Destroyed
                                    {
                                        runtime_windows.lock().remove(&event.label);
                                    }
                                    // P-11: the App process forwards
                                    // window-lifecycle events (resize,
                                    // move, focus, drag-drop, etc.) up
                                    // to Main for distribution to JS.
                                    // Repackage the same WindowEventPayload
                                    // as an EmitEvent packet and send it
                                    // back to the App process, where
                                    // `dispatch_packet_to_webview` will
                                    // surface it as a `ferrum-window-event`
                                    // CustomEvent in the WebView.
                                    //
                                    // Frame format expected by the App's
                                    // parser: `[u32 BE name_len][name bytes][body]`.
                                    let name_bytes = b"ferrum-window-event";
                                    let mut framed =
                                        Vec::with_capacity(4 + name_bytes.len() + payload.len());
                                    framed.extend_from_slice(&(name_bytes.len() as u32).to_be_bytes());
                                    framed.extend_from_slice(name_bytes);
                                    framed.extend_from_slice(payload);

                                    let relay_header =
                                        ferrum_ipc_protocol::messages::MessageHeader::new(
                                            ferrum_ipc_protocol::messages::MessageType::EmitEvent,
                                            0,
                                            0,
                                            0,
                                            framed.len() as u32,
                                        );
                                    let _ = router.dispatch_packet(
                                        ProcessIdentity::App,
                                        &relay_header,
                                        &framed,
                                    ).await;
                                }
                                ferrum_ipc_protocol::messages::MessageType::WindowCreated => {
                                    if let Ok(created) = serde_json::from_slice::<ferrum_ipc_protocol::messages::WindowCreatedPayload>(payload)
                                    {
                                        window_creation_acknowledgements.lock().insert(created.config.label.clone());
                                        if created.runtime {
                                            let mut windows = runtime_windows.lock();
                                            record_runtime_window(&mut windows, created.config);
                                        }
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::WebViewConsole => {
                                    if let Ok(console) = serde_json::from_slice::<ferrum_ipc_protocol::messages::WebViewConsolePayload>(payload) {
                                        println!("[WebView][{}][{}] {}", console.level, console.window_label, console.message);
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::TrayEvent => {
                                    // P-06: the App process forwards
                                    // tray-icon interactions (clicks,
                                    // menu selections) up to Main so
                                    // they survive window-close in
                                    // keep-alive mode. Repackage the
                                    // `TrayEventPayload` as an
                                    // `EmitEvent` packet and route it
                                    // back to the App process, where
                                    // the JS shim's `ferrum-event`
                                    // listener will fan it out to any
                                    // open WebView (or — when no
                                    // windows are open — leave it
                                    // queued for the next window that
                                    // appears, since the App process
                                    // discards UI events only when its
                                    // registry is empty).
                                    //
                                    // Frame format: `[u32 BE
                                    // name_len][name bytes][body]`,
                                    // mirroring the WindowEvent relay.
                                    let name_bytes = b"ferrum-tray-event";
                                    let mut framed = Vec::with_capacity(
                                        4 + name_bytes.len() + payload.len(),
                                    );
                                    framed.extend_from_slice(
                                        &(name_bytes.len() as u32).to_be_bytes(),
                                    );
                                    framed.extend_from_slice(name_bytes);
                                    framed.extend_from_slice(payload);

                                    let relay_header =
                                        ferrum_ipc_protocol::messages::MessageHeader::new(
                                            ferrum_ipc_protocol::messages::MessageType::EmitEvent,
                                            0,
                                            0,
                                            0,
                                            framed.len() as u32,
                                        );
                                    let _ = router
                                        .dispatch_packet(
                                            ProcessIdentity::App,
                                            &relay_header,
                                            &framed,
                                        )
                                        .await;
                                }
                                ferrum_ipc_protocol::messages::MessageType::MenuEvent => {
                                    // P-23: App process forwards menu-item
                                    // selections up to Main when zero windows exist.
                                    // Repackage as an `EmitEvent` packet and route it
                                    // back to the App process.
                                    let name_bytes = b"ferrum-menu-event";
                                    let mut framed =
                                        Vec::with_capacity(4 + name_bytes.len() + payload.len());
                                    framed.extend_from_slice(&(name_bytes.len() as u32).to_be_bytes());
                                    framed.extend_from_slice(name_bytes);
                                    framed.extend_from_slice(payload);

                                    let relay_header =
                                        ferrum_ipc_protocol::messages::MessageHeader::new(
                                            ferrum_ipc_protocol::messages::MessageType::EmitEvent,
                                            0,
                                            0,
                                            0,
                                            framed.len() as u32,
                                        );
                                    let _ = router.dispatch_packet(
                                        ProcessIdentity::App,
                                        &relay_header,
                                        &framed,
                                    ).await;
                                }
                                ferrum_ipc_protocol::messages::MessageType::PluginResponse => {
                                    // P-21: the broker has forwarded a
                                    // worker's `PluginWorkerResult`
                                    // payload up as a JSON
                                    // `PluginResponsePayload`. Decode
                                    // it, then ship a
                                    // `CommandResponse` envelope
                                    // (`{ok|err}` JSON, matching the
                                    // Main's local-handler shape) back
                                    // to the App so its
                                    // `dispatch_packet_to_webview`
                                    // resolver can resolve the JS
                                    // Promise that triggered the
                                    // invoke.
                                    //
                                    // The broker carries the
                                    // `request_id` (= the original JS
                                    // App-side sequence_id). We shove
                                    // it back into the `sequence_id`
                                    // field of the `CommandResponse`
                                    // header so the App's
                                    // `pending.remove(seq)` lookup
                                    // finds the right js_id.
                                    match serde_json::from_slice::<ferrum_ipc_protocol::messages::PluginResponsePayload>(payload) {
                                        Ok(resp) => {
                                            // The worker sends raw
                                            // bytes (today these are
                                            // just whatever the
                                            // `__ferrum_abi_invoke`
                                            // host call returned). We
                                            // wrap them as `{ok}` if
                                            // they parse as JSON,
                                            // otherwise we pass them
                                            // through as a string
                                            // inside `{ok}`.
                                            let value = serde_json::from_slice::<serde_json::Value>(&resp.payload)
                                                .unwrap_or_else(|_| serde_json::Value::String(
                                                    String::from_utf8_lossy(&resp.payload).to_string()
                                                ));
                                            let envelope = if resp.success {
                                                serde_json::json!({ "ok": value })
                                            } else {
                                                serde_json::json!({ "err": value })
                                            };
                                            let envelope_bytes = serde_json::to_vec(&envelope)
                                                .unwrap_or_else(|_| b"{\"err\":\"PluginResponse serialise failed\"}".to_vec());
                                            let reply_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                resp.request_id as u32,
                                                0, 0,
                                                envelope_bytes.len() as u32,
                                            );
                                            if let Err(e) = router.dispatch_packet(
                                                ProcessIdentity::App,
                                                &reply_header,
                                                &envelope_bytes,
                                            ).await {
                                                eprintln!(
                                                    "[Main] PluginResponse → CommandResponse dispatch failed: {e:?}"
                                                );
                                            }
                                        }
                                        Err(e) => {
                                            eprintln!(
                                                "[Main] PluginResponse: bad JSON payload: {e}"
                                            );
                                        }
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::PluginWorkerResult => {
                                    match bincode::deserialize::<ferrum_ipc_protocol::messages::PluginWorkerResultPayload>(payload) {
                                        Ok(result) => {
                                            let value = serde_json::from_slice::<serde_json::Value>(&result.payload)
                                                .unwrap_or_else(|_| serde_json::Value::String(
                                                    String::from_utf8_lossy(&result.payload).to_string()
                                                ));
                                            let envelope = if result.success {
                                                serde_json::json!({ "ok": value })
                                            } else {
                                                serde_json::json!({ "err": value })
                                            };
                                            let envelope_bytes = serde_json::to_vec(&envelope)
                                                .unwrap_or_else(|_| b"{\"err\":\"Plugin result serialise failed\"}".to_vec());
                                            let reply_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                result.request_id as u32,
                                                0,
                                                0,
                                                envelope_bytes.len() as u32,
                                            );
                                            if let Err(error) = router.dispatch_packet(
                                                ProcessIdentity::App,
                                                &reply_header,
                                                &envelope_bytes,
                                            ).await {
                                                eprintln!("[Main] PluginWorkerResult dispatch failed: {error:?}");
                                            }
                                        }
                                        Err(error) => {
                                            eprintln!("[Main] PluginWorkerResult decode failed: {error}");
                                        }
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::PluginSpawned => {
                                    if let Ok(spawned) = serde_json::from_slice::<ferrum_ipc_protocol::messages::PluginSpawnedPayload>(payload) {
                                        println!("[Main] Plugin spawned: {} (pid={})", spawned.plugin_id, spawned.pid);
                                        let mut guard = self.plugin_workers.lock();
                                        guard.insert(spawned.plugin_id, spawned.pid);
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::PluginCrashed => {
                                    if let Ok(crashed) = serde_json::from_slice::<ferrum_ipc_protocol::messages::PluginSpawnedPayload>(payload) {
                                        println!("[Main] Plugin stopped: {} (pid={})", crashed.plugin_id, crashed.pid);
                                        let mut guard = self.plugin_workers.lock();
                                        guard.remove(&crashed.plugin_id);
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::SandboxAttestation => {
                                    // P-03: helper reports what its kernel
                                    // sandbox actually did. Log it and
                                    // remember it on the engine so future
                                    // decisions (asset-server tags, debug
                                    // overlay, telemetry) can correlate
                                    // with the real outcome rather than
                                    // what ferrum.config.json claimed.
                                    if let Ok(report) = serde_json::from_slice::<
                                        ferrum_ipc_protocol::messages::SandboxAttestationPayload,
                                    >(
                                        payload
                                    ) {
                                        let kind = report.outcome_kind.as_str();
                                        println!(
                                            "[Main] SandboxAttestation from {} helper: profile={} outcome={} policy={} reason={:?}",
                                            report.helper_type,
                                            report.profile,
                                            kind,
                                            report.policy,
                                            report.reason,
                                        );
                                        // The runtime truth — wire the
                                        // report onto the engine struct.
                                        self.record_sandbox_attestation(report);
                                    } else {
                                        println!(
                                            "[Main] SandboxAttestation received but payload failed to parse"
                                        );
                                    }
                                }
                                _ => {
                                    println!("[Main Process] Received message {:?} from {:?}", header.msg_type, identity);
                                    crate::ipc::wake_event_loop();
                                }
                            }
                        }
                }
            } => {}
        }
    }

    /// Triggers immediate engine termination, cleanly killing all
    /// tracking sandboxes.
    #[inline]
    pub fn trigger_shutdown(&self) {
        self.shutdown_requested
            .store(true, std::sync::atomic::Ordering::Release);
        self.shutdown_notifier.notify_one();
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn take_relaunch_request(&self) -> Option<Vec<String>> {
        self.relaunch_request.lock().take()
    }

    pub fn relaunch_requested(&self) -> bool {
        self.relaunch_request.lock().is_some()
    }

    /// Clones and exposes a shared atomic handle instance of the
    /// centralized IPC router mesh network.
    #[inline]
    pub fn router(&self) -> Arc<FerrumIpcRouter> {
        Arc::clone(&self.router)
    }

    /// Exposes a shared hook handle to the centralized capability
    /// enforcer matrix.
    #[inline]
    pub fn enforcer(&self) -> &CentralizedCapabilityEnforcer {
        &self.enforcer
    }

    /// Exposes a shared atomic handle instance of the centralized
    /// application configuration.
    #[inline]
    pub fn config(&self) -> Arc<crate::host::config::FerrumConfig> {
        Arc::clone(&self.config)
    }

    pub fn runtime_windows(&self) -> Vec<ferrum_ipc_protocol::messages::WindowConfig> {
        let mut windows: Vec<_> = self.runtime_windows.lock().values().cloned().collect();
        windows.sort_by(|left, right| left.label.cmp(&right.label));
        windows
    }

    pub fn begin_window_creation_generation(&self) {
        self.window_creation_acknowledgements.lock().clear();
    }

    pub fn window_creation_acknowledged(&self, label: &str) -> bool {
        self.window_creation_acknowledgements.lock().contains(label)
    }

    /// Exposes the shared process registry. Used by both Rust and JS
    /// code to spawn / list / kill tracked processes, and used by the
    /// shutdown path to walk every entry and tree-terminate.
    #[inline]
    pub fn process_registry(&self) -> Arc<ferrum_process_registry::ProcessRegistry> {
        Arc::clone(&self.process_registry)
    }

    /// Exposes the built-in proxy registry. The asset server, plugins,
    /// and any Rust-side HTTP code should obtain their [`ProxyClient`]
    /// from here so the active scope configs are honoured.
    #[inline]
    pub fn proxy_registry(&self) -> Arc<ferrum_net::ProxyRegistry> {
        Arc::clone(&self.proxy_registry)
    }

    /// Exposes the persistent app config store. The store is
    /// hierarchical (window / app / global), file-backed, and live-reloads
    /// from disk. Reads and writes from JS flow through this.
    #[inline]
    pub fn config_store(&self) -> Arc<ferrum_config::ConfigStore> {
        Arc::clone(&self.config_store)
    }

    /// Exposes the OS-keyring-backed secret store. Backed by macOS
    /// Keychain, Windows Credential Manager, or Linux Secret Service
    /// depending on the host platform.
    #[inline]
    pub fn secret_store(&self) -> Arc<ferrum_config::SecretStore> {
        Arc::clone(&self.secret_store)
    }

    /// Take ownership of the primary-side single-instance handle.
    ///
    /// Returns `None` if either (a) the lock was not acquired (i.e. a
    /// secondary flowed through and exited) or (b) the handle has
    /// already been moved into the forwarder. Calling this twice is
    /// safe; the second call returns `None`.
    pub fn take_single_instance(&mut self) -> Option<ferrum_single_instance::Primary> {
        self.single_instance.take()
    }

    /// Borrow the primary-side handle. The forwarder in `run_loop`
    /// uses this to drain secondary events.
    #[inline]
    pub fn single_instance(&self) -> Option<&ferrum_single_instance::Primary> {
        self.single_instance.as_ref()
    }

    /// Access the auto-updater runtime. The framework shares this
    /// with the `updater:*` invoke handlers and the on-launch check.
    #[inline]
    pub fn updater(&self) -> Arc<ferrum_updater::UpdaterRuntime> {
        Arc::clone(&self.updater)
    }
}

fn validate_command_caller(
    identity: ProcessIdentity,
    request: &ferrum_ipc_protocol::messages::CommandRequest,
) -> Result<(), &'static str> {
    match (identity, request.caller.as_ref()) {
        (ProcessIdentity::App, Some(caller)) => {
            if caller.window_label.is_empty() || caller.window_label.len() > 128 {
                return Err("invalid window label");
            }
            if caller.document_origin.is_empty() || caller.document_origin.len() > 2_048 {
                return Err("invalid document origin length");
            }
            let origin = url::Url::parse(&caller.document_origin)
                .map_err(|_| "document origin is not a valid URL")?;
            if crate::security_policy::is_dangerous_scheme(origin.scheme()) {
                return Err("dangerous document origin scheme");
            }
            Ok(())
        }
        (ProcessIdentity::App, None) => Err("App invokes require trusted WebView metadata"),
        (_, Some(_)) => Err("only the App helper may assert WebView metadata"),
        (_, None) => Ok(()),
    }
}

/// Compute the on-disk config directory: `<project>/.ferrumite/config`
/// (resolved relative to the current working directory). The directory
/// is created on demand by [`ferrum_config::ConfigStore::new`].
fn config_file_dir() -> std::path::PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .join(".ferrumite")
        .join("config")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::config::{FerrumConfig, PermissionRule, PermissionScope};

    fn command_request(
        caller: Option<ferrum_ipc_protocol::messages::CommandCaller>,
    ) -> ferrum_ipc_protocol::messages::CommandRequest {
        ferrum_ipc_protocol::messages::CommandRequest {
            name: "test:command".to_string(),
            args: serde_json::Value::Null,
            caller,
        }
    }

    #[test]
    fn runtime_window_registry_is_bounded_and_updates_existing_labels() {
        let mut windows = std::collections::HashMap::new();
        for index in 0..MAX_RUNTIME_WINDOWS {
            assert!(record_runtime_window(
                &mut windows,
                ferrum_ipc_protocol::messages::WindowConfig {
                    label: format!("runtime-{index}"),
                    ..Default::default()
                },
            ));
        }
        assert!(!record_runtime_window(
            &mut windows,
            ferrum_ipc_protocol::messages::WindowConfig {
                label: "overflow".to_string(),
                ..Default::default()
            },
        ));
        assert!(record_runtime_window(
            &mut windows,
            ferrum_ipc_protocol::messages::WindowConfig {
                label: "runtime-0".to_string(),
                title: "updated".to_string(),
                ..Default::default()
            },
        ));
        assert_eq!(windows["runtime-0"].title, "updated");
    }

    #[test]
    fn window_creation_acknowledgements_are_scoped_to_one_generation() {
        let core = FerrumEngineCore::bootstrap_for_test(FerrumConfig::default());
        core.window_creation_acknowledgements
            .lock()
            .insert("main".to_string());
        assert!(core.window_creation_acknowledged("main"));

        core.begin_window_creation_generation();

        assert!(!core.window_creation_acknowledged("main"));
    }

    #[test]
    fn app_commands_require_valid_webview_caller_metadata() {
        assert_eq!(
            validate_command_caller(ProcessIdentity::App, &command_request(None)),
            Err("App invokes require trusted WebView metadata")
        );
        assert!(
            validate_command_caller(
                ProcessIdentity::App,
                &command_request(Some(ferrum_ipc_protocol::messages::CommandCaller {
                    window_label: "main".to_string(),
                    document_origin: "ferrum://app/index.html".to_string(),
                }))
            )
            .is_ok()
        );
        assert_eq!(
            validate_command_caller(
                ProcessIdentity::App,
                &command_request(Some(ferrum_ipc_protocol::messages::CommandCaller {
                    window_label: "main".to_string(),
                    document_origin: "javascript:alert(1)".to_string(),
                }))
            ),
            Err("dangerous document origin scheme")
        );
    }

    #[test]
    fn non_app_processes_cannot_assert_webview_identity() {
        let request = command_request(Some(ferrum_ipc_protocol::messages::CommandCaller {
            window_label: "main".to_string(),
            document_origin: "ferrum://app/index.html".to_string(),
        }));
        assert_eq!(
            validate_command_caller(ProcessIdentity::PluginBroker, &request),
            Err("only the App helper may assert WebView metadata")
        );
        assert!(
            validate_command_caller(ProcessIdentity::PluginBroker, &command_request(None)).is_ok()
        );
    }

    #[test]
    fn bundle_font_urls_are_confined_and_encoded() {
        let root = std::env::temp_dir().join(format!(
            "ferrum-font-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(root.join("fonts/brand family")).unwrap();
        std::fs::write(root.join("fonts/brand family/Regular.woff2"), b"font").unwrap();

        let url = crate::commands::font::resolve_bundle_font_url_from(
            "fonts/brand family/Regular.woff2",
            &root,
            "ferrum://app",
        )
        .unwrap();
        assert_eq!(url, "ferrum://app/fonts/brand%20family/Regular%2Ewoff2");
        assert!(
            crate::commands::font::resolve_bundle_font_url_from(
                "../secret.ttf",
                &root,
                "ferrum://app"
            )
            .is_err()
        );
        assert!(
            crate::commands::font::resolve_bundle_font_url_from(
                "fonts/icon.svg",
                &root,
                "ferrum://app"
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// Format a `serde_json::Value` error into a searchable string.
    /// `http:fetch` (and several other handlers) return either a
    /// `String`-shaped error or an `{"err": "..."}` object — tests
    /// need to find substrings in both shapes, so we normalise.
    fn err_format(v: &serde_json::Value) -> String {
        match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Object(map) => match map.get("err") {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => v.to_string(),
            },
            _ => v.to_string(),
        }
    }

    #[tokio::test]
    async fn test_http_fetch_permission_denied() {
        let config = FerrumConfig::default();
        let core = FerrumEngineCore::bootstrap_for_test(config);

        let args = serde_json::json!({
            "url": "https://api.example.com/data",
            "method": "GET"
        });

        let res = core.router().invoke_command("http:fetch", args);
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::Value::String("Permission denied: network:fetch".into())
        );
    }

    #[tokio::test]
    async fn test_http_fetch_permission_allowed() {
        let mut config = FerrumConfig::default();
        config.permissions.rules.push(PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![PermissionScope::Simple(
                "https://*.example.com/*".to_string(),
            )],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);

        let args = serde_json::json!({
            "url": "https://invalid.domain.example.com/data",
            "method": "GET"
        });

        let res = core.router().invoke_command("http:fetch", args);
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let err_str = err.as_str().unwrap_or("");
        assert!(
            err_str.contains("HTTP request failed")
                || err_str.contains("dns")
                || err_str.contains("error")
                || err_str.contains("failed")
        );
    }

    // SSRF guard integration tests. The guard runs *before*
    // the enforcer, so even granting a wildcard `network:fetch` rule
    // must NOT allow private/loopback hosts. Each test below
    // grants a wide allowlist and then sends an adversarial URL;
    // the expected outcome is a structured rejection from the
    // guard, not a connect attempt.

    #[tokio::test]
    async fn ssrf_guard_blocks_cloud_metadata_ip() {
        let mut config = FerrumConfig::default();
        // Wildcard allow — proves the enforcer isn't the gate.
        config.permissions.rules.push(PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![PermissionScope::Simple("*".to_string())],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "http:fetch",
            serde_json::json!({
                "url": "http://169.254.169.254/latest/meta-data/iam/info",
                "method": "GET"
            }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let err_str = err_format(&err);
        assert!(
            err_str.contains("SSRF guard rejected") && err_str.contains("169.254.169.254"),
            "expected SSRF guard rejection, got: {err_str}"
        );
    }

    #[tokio::test]
    async fn ssrf_guard_blocks_localhost() {
        let mut config = FerrumConfig::default();
        config.permissions.rules.push(PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![PermissionScope::Simple("*".to_string())],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "http:fetch",
            serde_json::json!({
                "url": "http://localhost:8080/admin",
                "method": "GET"
            }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let err_str = err_format(&err);
        assert!(
            err_str.contains("SSRF guard rejected") && err_str.contains("localhost"),
            "expected SSRF guard rejection for localhost, got: {err_str}"
        );
    }

    #[tokio::test]
    async fn ssrf_guard_blocks_private_network_ip() {
        let mut config = FerrumConfig::default();
        config.permissions.rules.push(PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![PermissionScope::Simple("*".to_string())],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "http:fetch",
            serde_json::json!({
                "url": "http://10.0.0.1/internal-api",
                "method": "GET"
            }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let err_str = err_format(&err);
        assert!(
            err_str.contains("SSRF guard rejected") && err_str.contains("10.0.0.1"),
            "expected SSRF guard rejection for RFC1918 IP, got: {err_str}"
        );
    }

    #[tokio::test]
    async fn ssrf_guard_blocks_file_scheme() {
        let mut config = FerrumConfig::default();
        config.permissions.rules.push(PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![PermissionScope::Simple("*".to_string())],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "http:fetch",
            serde_json::json!({
                "url": "file:///etc/passwd",
                "method": "GET"
            }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let err_str = err_format(&err);
        assert!(
            err_str.contains("SSRF guard rejected") && err_str.contains("file"),
            "expected SSRF guard rejection for file: scheme, got: {err_str}"
        );
    }

    #[tokio::test]
    async fn ssrf_guard_blocks_ftp_scheme() {
        // ftp:// is another classic SSRF vector — some servers
        // allow ftp even when http is locked down, and ftp can
        // exfiltrate data via PASV responses.
        let mut config = FerrumConfig::default();
        config.permissions.rules.push(PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![PermissionScope::Simple("*".to_string())],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "http:fetch",
            serde_json::json!({
                "url": "ftp://internal.example.com/secret",
                "method": "GET"
            }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let err_str = err_format(&err);
        assert!(
            err_str.contains("SSRF guard rejected") && err_str.contains("ftp"),
            "expected SSRF guard rejection for ftp: scheme, got: {err_str}"
        );
    }

    #[tokio::test]
    async fn test_shell_open_url_file_scheme_rejected() {
        let mut config = FerrumConfig::default();
        config.permissions.rules.push(PermissionRule {
            identifier: "shell:open-url".to_string(),
            allow: vec![PermissionScope::Simple("*".to_string())],
            deny: vec![],
        });
        let core = FerrumEngineCore::bootstrap_for_test(config);

        let args = serde_json::json!({
            "url": "file:///etc/passwd"
        });

        let res = core.router().invoke_command("shell:open-url", args);
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::json!({ "err": "Permission denied: shell:open-url" })
        );
    }

    #[tokio::test]
    async fn test_shell_open_url_permission_denied() {
        let config = FerrumConfig::default();
        let core = FerrumEngineCore::bootstrap_for_test(config);

        let args = serde_json::json!({
            "url": "https://example.com"
        });

        let res = core.router().invoke_command("shell:open-url", args);
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::json!({ "err": "Permission denied: shell:open-url" })
        );
    }

    #[tokio::test]
    async fn test_shell_open_path_permission_denied() {
        let config = FerrumConfig::default();
        let core = FerrumEngineCore::bootstrap_for_test(config);

        let args = serde_json::json!({
            "path": "/etc/passwd"
        });

        let res = core.router().invoke_command("shell:open-path", args);
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::json!({ "err": "Permission denied: shell:open-path" })
        );
    }

    #[tokio::test]
    async fn test_process_spawn_permission_denied() {
        let config = FerrumConfig::default();
        let core = FerrumEngineCore::bootstrap_for_test(config);

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let args = serde_json::json!({
            "command": "ls",
            "args": ["-la"]
        });

        let res = core.router().invoke_command("process:spawn", args);
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::json!({ "err": "Permission denied for process:spawn" })
        );
    }

    // P-27: `process:list` and `process:get` were previously
    // ungated — they exposed the full process table (program, args,
    // PID, env) to every page. They must now consult the enforcer
    // just like `process:spawn`. Default-deny applies when no rule
    // is configured.
    #[tokio::test]
    async fn test_process_list_permission_denied() {
        let config = FerrumConfig::default();
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core
            .router()
            .invoke_command("process:list", serde_json::json!({}));
        assert!(res.is_some(), "process:list must be registered");
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::json!({ "err": "Permission denied for process:list" })
        );
    }

    #[tokio::test]
    async fn test_process_get_permission_denied() {
        let config = FerrumConfig::default();
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Random-but-valid UUID so the handler reaches the
        // enforcer check before noticing the id does not exist.
        let res = core.router().invoke_command(
            "process:get",
            serde_json::json!({ "id": uuid::Uuid::new_v4().to_string() }),
        );
        assert!(res.is_some(), "process:get must be registered");
        let err = res.unwrap().unwrap_err();
        assert_eq!(
            err,
            serde_json::json!({ "err": "Permission denied for process:get" })
        );
    }

    // P-27: even with `process:spawn` granted, a spec with an empty
    // `program` must be rejected before reaching the OS. Two layers:
    // (a) missing field is rejected by serde itself with
    // "missing field `program`"; (b) an explicit empty string is
    // caught by `SpawnSpec::validate()` with the structured
    // `EmptyProgram` error. This test covers (b) — the harder case.
    #[tokio::test]
    async fn test_process_spawn_rejects_empty_program() {
        let mut config = FerrumConfig::default();
        config
            .permissions
            .rules
            .push(crate::host::config::PermissionRule {
                identifier: "process:spawn".to_string(),
                allow: vec![],
                deny: vec![],
            });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "process:spawn",
            serde_json::json!({ "program": "", "args": ["-la"] }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let msg = err["err"].as_str().unwrap_or("");
        assert!(
            msg.contains("SpawnSpec.program is empty"),
            "expected structured empty-program error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn test_process_spawn_rejects_missing_program_field() {
        // Layer (a) from the doc-comment above: serde must reject a
        // spec that omits `program` entirely. This is the first line
        // of defence; the structured `EmptyProgram` error only
        // applies to explicit empty/whitespace strings.
        let mut config = FerrumConfig::default();
        config
            .permissions
            .rules
            .push(crate::host::config::PermissionRule {
                identifier: "process:spawn".to_string(),
                allow: vec![],
                deny: vec![],
            });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core
            .router()
            .invoke_command("process:spawn", serde_json::json!({ "args": ["-la"] }));
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let msg = err["err"].as_str().unwrap_or("");
        assert!(
            msg.contains("invalid spec") && msg.contains("program"),
            "expected serde error referencing missing program field, got: {msg}"
        );
    }

    #[tokio::test]
    async fn test_process_spawn_rejects_zero_capture_buffer() {
        let mut config = FerrumConfig::default();
        config
            .permissions
            .rules
            .push(crate::host::config::PermissionRule {
                identifier: "process:spawn".to_string(),
                allow: vec![],
                deny: vec![],
            });
        let core = FerrumEngineCore::bootstrap_for_test(config);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let res = core.router().invoke_command(
            "process:spawn",
            serde_json::json!({
                "program": "/bin/true",
                "capture_stdout_buffer": 0
            }),
        );
        assert!(res.is_some());
        let err = res.unwrap().unwrap_err();
        let msg = err["err"].as_str().unwrap_or("");
        assert!(
            msg.contains("capture_stdout_buffer"),
            "expected structured capture-buffer error, got: {msg}"
        );
    }
}

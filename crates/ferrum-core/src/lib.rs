// Inside /crates/ferrum-core/src/lib.rs

pub mod app_process;
pub mod ferrum_protocol;
pub mod fs_watcher;
pub mod glob;
pub mod host;
pub mod ipc;
pub mod menu;
pub mod plugin_host;
pub mod plugin_worker;
pub mod security_policy;
pub mod ssrf_guard;
pub mod window_state;

pub use ferrum_macro::ferrum_command as command;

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
    os_services: Arc<ferrum_os::OsServices>,
    /// Shared-memory segment registry for zero-copy JS ↔ Rust bulk
    /// transfers. Lives on the Main process; the App process
    /// re-attaches by OS id, so only the id string crosses the IPC
    /// boundary.
    shm_registry: Arc<ferrum_shm_bridge::ShmRegistry>,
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
    fs_watchers: Arc<fs_watcher::FsWatcherRegistry>,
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
}

impl FerrumEngineCore {
    /// Bootstraps the main-process state. The app process is spawned
    /// separately via `AppBuilder::app_process_mode` and the
    /// `ferrum-helper --type=app` binary; this function just
    /// initialises the in-process router + enforcer + config.
    pub fn bootstrap() -> Result<Self, Box<dyn std::error::Error>> {
        let router = Arc::new(FerrumIpcRouter::new());
        let config = Arc::new(crate::host::config::FerrumConfig::load());
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(
            config.permissions.clone(),
        ));
        let shutdown_notifier = Arc::new(Notify::new());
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
        register_app_lifecycle_commands(&router, Arc::clone(&rollback_slot));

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
        register_plugin_commands(&router, Arc::clone(&plugin_workers));

        Ok(Self {
            router,
            enforcer,
            shutdown_notifier,
            config,
            process_registry,
            proxy_registry,
            config_store,
            secret_store,
            os_services,
            shm_registry,
            single_instance: None,
            updater,
            fs_watchers,
            rollback_registry: Arc::clone(&rollback_slot),
            plugin_workers,
            sandbox_attestations: Arc::new(parking_lot::Mutex::new(
                std::collections::HashMap::new(),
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
        register_plugin_commands(&router, Arc::clone(&plugin_workers));
        register_http_commands(&router, &enforcer, &proxy_registry);
        register_font_commands(&router);

        Self {
            router,
            enforcer,
            shutdown_notifier,
            config: Arc::new(config),
            process_registry,
            proxy_registry,
            config_store,
            secret_store,
            os_services,
            shm_registry,
            single_instance: None,
            updater,
            fs_watchers,
            rollback_registry: Arc::new(parking_lot::Mutex::new(None)),
            plugin_workers,
            sandbox_attestations: Arc::new(parking_lot::Mutex::new(
                std::collections::HashMap::new(),
            )),
        }
    }

    pub fn plugin_workers(
        &self,
    ) -> Arc<parking_lot::Mutex<std::collections::HashMap<String, u32>>> {
        Arc::clone(&self.plugin_workers)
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

        // Periodic Framework Heartbeat (Emitting events to UI)
        let router_heartbeat = Arc::clone(&self.router);
        tokio::spawn(async move {
            let mut count = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                count += 1;
                let _ = router_heartbeat.emit_event(
                    "heartbeat".to_string(),
                    serde_json::json!({ "tick": count, "uptime": count * 2 }),
                );
            }
        });

        // Periodic Zero-Copy Binary Event (Emitting theme color pulses to UI)
        let router_binary = Arc::clone(&self.router);
        tokio::spawn(async move {
            let colors = vec![
                vec![67, 97, 238],  // HSL tailored primary blue: #4361ee
                vec![247, 37, 133], // Hot pink: #f72585
                vec![114, 9, 183],  // Deep purple: #7209b7
                vec![58, 12, 163],  // Royal indigo: #3a0ca3
                vec![76, 201, 240], // Neon cyan: #4cc9f0
                vec![241, 90, 34],  // Vibrant orange: #f15a22
            ];
            let mut index = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let color = &colors[index % colors.len()];
                let _ = router_binary.emit_binary_event("color_pulse".to_string(), color.clone());
                index += 1;
            }
        });

        tokio::select! {
            _ = shutdown.notified() => {
                println!("[Main Process] Teardown intercept triggered. Purging node tracking queues...");
            }
            _ = async {
                while let Some((identity, packet)) = router.next_message().await {
                    let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
                    if packet.len() >= header_size {
                        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
                            let payload = &packet[header_size..];

                            match header.msg_type {
                                ferrum_ipc_protocol::messages::MessageType::InvokeCommand => {
                                    if let Ok(req) = serde_json::from_slice::<ferrum_ipc_protocol::messages::CommandRequest>(payload) {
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
                                            let inner_payload = match serde_json::to_vec(&inner_args) {
                                                Ok(b) => b,
                                                Err(_) => Vec::new(),
                                            };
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
                                            let envelope = match serde_json::from_slice::<serde_json::Value>(&resp.payload) {
                                                Ok(v) => serde_json::json!({ "ok": v }),
                                                Err(_) => {
                                                    let s = String::from_utf8_lossy(&resp.payload).to_string();
                                                    serde_json::json!({ "ok": s })
                                                }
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
                }
            } => {}
        }
    }

    /// Triggers immediate engine termination, cleanly killing all
    /// tracking sandboxes.
    #[inline]
    pub fn trigger_shutdown(&self) {
        self.shutdown_notifier.notify_one();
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

/// Compute the on-disk config directory: `<project>/.ferrumite/config`
/// (resolved relative to the current working directory). The directory
/// is created on demand by [`ferrum_config::ConfigStore::new`].
fn config_file_dir() -> std::path::PathBuf {
    let dir = std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .join(".ferrumite")
        .join("config");
    dir
}

/// Register `process:spawn`, `process:list`, `process:get`,
/// `process:kill`, `process:kill-tree`, `process:shutdown-all` invoke
/// handlers on the router. Each handler is synchronous — it grabs
/// the registry, performs the operation, and returns either the
/// resulting JSON or a structured error.
fn register_process_commands(
    router: &Arc<FerrumIpcRouter>,
    registry: &Arc<ferrum_process_registry::ProcessRegistry>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    use std::collections::HashMap;
    use std::str::FromStr;

    let r = Arc::clone(registry);

    // process:spawn — args is a `SpawnSpec`-shaped JSON object.
    let r_spawn = Arc::clone(&r);
    let router_spawn = Arc::clone(router);
    let e_spawn = Arc::clone(enforcer);
    tokio::spawn(async move {
        router_spawn.register_command(
            "process:spawn".to_string(),
            move |args: serde_json::Value| {
                if !e_spawn.verify_generic_permission("process:spawn") {
                    return Err(
                        serde_json::json!({ "err": "Permission denied for process:spawn" }),
                    );
                }
                let spec: ferrum_process_registry::SpawnSpec = serde_json::from_value(args)
                    .map_err(|e| serde_json::json!({ "err": format!("invalid spec: {e}") }))?;
                // P-27: reject empty/whitespace programs and zero
                // capture buffers before we touch the registry. The
                // OS-level error messages from `tokio::process` for
                // these shapes are inconsistent across platforms
                // (Linux returns ENOENT, Windows returns a generic
                // OS error), so we surface a single structured error
                // the shim can match on.
                spec.validate()
                    .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
                let registry = Arc::clone(&r_spawn);
                // We need to drive the spawn on a tokio runtime —
                // `ProcessRegistry::spawn` is sync but uses
                // `tokio::process::Command::spawn` internally,
                // which requires a runtime to be in scope. Use
                // a blocking closure: hand off to a worker
                // thread that owns its own current-thread
                // runtime.
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap();
                    let res = rt.block_on(async { registry.spawn(spec) });
                    let _ = tx.send(res);
                });
                let result = rx
                    .recv()
                    .map_err(|_| serde_json::json!({ "err": "spawn thread died" }))?;
                match result {
                    Ok((id, pid)) => Ok(serde_json::json!({
                        "ok": { "id": id.to_string(), "pid": pid }
                    })),
                    Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
                }
            },
        );
    });

    // process:list
    let r_list = Arc::clone(&r);
    let router_list = Arc::clone(router);
    let e_list = Arc::clone(enforcer);
    tokio::spawn(async move {
        router_list.register_command(
            "process:list".to_string(),
            move |_args: serde_json::Value| {
                // P-27: `process:list` exposes the full process
                // table (program, args, status, PID, parent). Was
                // previously ungated — that leaks whether private
                // processes are running (e.g. another plugin's
                // child) to every page. The capability is now
                // required exactly like `process:spawn`.
                if !e_list.verify_generic_permission("process:list") {
                    return Err(serde_json::json!({ "err": "Permission denied for process:list" }));
                }
                let summaries: Vec<serde_json::Value> = r_list
                    .list()
                    .into_iter()
                    .map(|s| serde_json::to_value(&s).unwrap_or(serde_json::Value::Null))
                    .collect();
                Ok(serde_json::json!({ "ok": summaries }))
            },
        );
    });

    // process:get
    let r_get = Arc::clone(&r);
    let router_get = Arc::clone(router);
    let e_get = Arc::clone(enforcer);
    tokio::spawn(async move {
        router_get.register_command("process:get".to_string(), move |args: serde_json::Value| {
            // P-27: same gap as `process:list`. Returning a single
            // entry still reveals program/args/env of any tracked
            // process, including the user's private ones. Gate it.
            if !e_get.verify_generic_permission("process:get") {
                return Err(serde_json::json!({ "err": "Permission denied for process:get" }));
            }
            let id_str = args
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| serde_json::json!({ "err": "missing id" }))?;
            let id = uuid::Uuid::from_str(id_str)
                .map_err(|e| serde_json::json!({ "err": format!("bad id: {e}") }))?;
            let id = ferrum_process_registry::ProcessId(id);
            let entry = r_get
                .get(id)
                .ok_or_else(|| serde_json::json!({ "err": "not found" }))?;
            Ok(serde_json::to_value(&entry).unwrap_or(serde_json::Value::Null))
        });
    });

    // process:kill
    let r_kill = Arc::clone(&r);
    let router_kill = Arc::clone(router);
    let e_kill = Arc::clone(enforcer);
    tokio::spawn(async move {
        router_kill.register_command(
            "process:kill".to_string(),
            move |args: serde_json::Value| {
                if !e_kill.verify_generic_permission("process:kill") {
                    return Err(serde_json::json!({ "err": "Permission denied for process:kill" }));
                }
                let (id, signal) = parse_kill_args(args)?;
                let registry = Arc::clone(&r_kill);
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let res = registry.kill(id, signal);
                    let _ = tx.send(res);
                });
                rx.recv()
                    .map_err(|_| serde_json::json!({ "err": "kill thread died" }))?
                    .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
                Ok(serde_json::json!({ "ok": true }))
            },
        );
    });

    // process:kill-tree
    let r_kt = Arc::clone(&r);
    let router_kt = Arc::clone(router);
    let e_kt = Arc::clone(enforcer);
    tokio::spawn(async move {
        router_kt.register_command(
            "process:kill-tree".to_string(),
            move |args: serde_json::Value| {
                if !e_kt.verify_generic_permission("process:kill-tree") {
                    return Err(
                        serde_json::json!({ "err": "Permission denied for process:kill-tree" }),
                    );
                }
                let (id, grace_ms) = parse_kill_tree_args(args)?;
                let registry = Arc::clone(&r_kt);
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let res = registry.kill_tree(id, grace_ms);
                    let _ = tx.send(res);
                });
                let total = rx
                    .recv()
                    .map_err(|_| serde_json::json!({ "err": "kill-tree thread died" }))?
                    .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
                Ok(serde_json::json!({ "ok": { "killed": total } }))
            },
        );
    });

    // process:shutdown-all
    let r_sa = Arc::clone(&r);
    let router_sa = Arc::clone(router);
    let e_sa = Arc::clone(enforcer);
    tokio::spawn(async move {
        router_sa.register_command(
            "process:shutdown-all".to_string(),
            move |args: serde_json::Value| {
                if !e_sa.verify_generic_permission("process:shutdown-all") {
                    return Err(
                        serde_json::json!({ "err": "Permission denied for process:shutdown-all" }),
                    );
                }
                let grace_ms = args
                    .get("grace_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5000);
                let registry = Arc::clone(&r_sa);
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let res = registry.shutdown_all(grace_ms);
                    let _ = tx.send(res);
                });
                rx.recv()
                    .map_err(|_| serde_json::json!({ "err": "shutdown thread died" }))?
                    .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
                Ok(serde_json::json!({ "ok": true }))
            },
        );
    });

    // Avoid unused-import warning for HashMap (kept for forward
    // compatibility with additional process commands).
    let _ = std::marker::PhantomData::<HashMap<String, String>>;
}

fn parse_kill_args(
    args: serde_json::Value,
) -> Result<
    (
        ferrum_process_registry::ProcessId,
        ferrum_process_registry::Signal,
    ),
    serde_json::Value,
> {
    use std::str::FromStr;
    let id_str = args
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| serde_json::json!({ "err": "missing id" }))?;
    let uuid = uuid::Uuid::from_str(id_str)
        .map_err(|e| serde_json::json!({ "err": format!("bad id: {e}") }))?;
    let signal_str = args
        .get("signal")
        .and_then(|v| v.as_str())
        .unwrap_or("term");
    let signal = match signal_str {
        "kill" => ferrum_process_registry::Signal::Kill,
        "term" => ferrum_process_registry::Signal::Term,
        "int" | "interrupt" => ferrum_process_registry::Signal::Interrupt,
        "hup" | "hangup" => ferrum_process_registry::Signal::Hangup,
        _ => return Err(serde_json::json!({ "err": "unknown signal" })),
    };
    Ok((ferrum_process_registry::ProcessId(uuid), signal))
}

fn parse_kill_tree_args(
    args: serde_json::Value,
) -> Result<(ferrum_process_registry::ProcessId, u64), serde_json::Value> {
    use std::str::FromStr;
    let id_str = args
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| serde_json::json!({ "err": "missing id" }))?;
    let uuid = uuid::Uuid::from_str(id_str)
        .map_err(|e| serde_json::json!({ "err": format!("bad id: {e}") }))?;
    let grace_ms = args
        .get("grace_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(5000);
    Ok((ferrum_process_registry::ProcessId(uuid), grace_ms))
}

/// Bridge between `ferrum_process_registry::ProcessRegistry` and the
/// IPC mesh. Every state change becomes a `MessageType::ProcessEvent`
/// packet routed to the App process so it can `evaluate_javascript`
/// `ferrum-process-event` CustomEvents on every WebView.
fn install_process_event_forwarder(
    router: &Arc<FerrumIpcRouter>,
    registry: &Arc<ferrum_process_registry::ProcessRegistry>,
) {
    use async_trait::async_trait;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use ferrum_ipc_protocol::messages::{
        MessageHeader, MessageType, ProcessEventKind, ProcessEventPayload, ProcessStreamChunkWire,
        StreamChannel,
    };
    use ferrum_process_registry::{ProcessId, ProcessListener, ProcessStatus};
    use parking_lot::Mutex;
    use std::collections::HashMap;

    struct IpcForwarder {
        router: Arc<FerrumIpcRouter>,
        /// Monotonic per-(process, channel) sequence counter for chunk
        /// events. Bumped under a parking_lot mutex because the chunk
        /// pump calls into us off-thread.
        chunk_seq: Mutex<HashMap<(ProcessId, StreamChannel), u64>>,
    }

    impl IpcForwarder {
        fn new(router: Arc<FerrumIpcRouter>) -> Self {
            Self {
                router,
                chunk_seq: Mutex::new(HashMap::new()),
            }
        }

        fn dispatch_event(
            &self,
            id: ferrum_process_registry::ProcessId,
            kind: ProcessEventKind,
            pid: u32,
            data: Option<serde_json::Value>,
        ) {
            let payload_struct = ProcessEventPayload {
                kind,
                id: id.to_string(),
                pid,
                data,
            };
            let payload = match serde_json::to_vec(&payload_struct) {
                Ok(p) => p,
                Err(_) => return,
            };
            let header =
                MessageHeader::new(MessageType::ProcessEvent, 0, 0, 0, payload.len() as u32);
            let router = Arc::clone(&self.router);
            tokio::spawn(async move {
                use crate::ipc::ProcessIdentity;
                let _ = router.dispatch_packet(ProcessIdentity::App, &header, &payload);
            });
        }

        fn dispatch_chunk(
            &self,
            id: ferrum_process_registry::ProcessId,
            channel: StreamChannel,
            bytes: &[u8],
            offset_in_stream: u64,
        ) {
            let seq = {
                let mut guard = self.chunk_seq.lock();
                let counter = guard.get_mut(&(id, channel)).copied().unwrap_or(0);
                let next = counter.saturating_add(1);
                guard.insert((id, channel), next);
                next
            };
            let wire = ProcessStreamChunkWire {
                id: id.to_string(),
                channel,
                seq,
                data_b64: BASE64.encode(bytes),
                offset_in_stream,
            };
            let payload = match serde_json::to_vec(&wire) {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(?e, "failed to serialize ProcessStreamChunkWire");
                    return;
                }
            };
            let header = MessageHeader::new(
                MessageType::ProcessStreamChunk,
                0,
                0,
                0,
                payload.len() as u32,
            );
            let router = Arc::clone(&self.router);
            tokio::spawn(async move {
                use crate::ipc::ProcessIdentity;
                let _ = router.dispatch_packet(ProcessIdentity::App, &header, &payload);
            });
        }
    }

    #[async_trait]
    impl ProcessListener for IpcForwarder {
        fn on_status_changed(&self, id: ferrum_process_registry::ProcessId, status: ProcessStatus) {
            let (kind, pid, data) = match &status {
                ProcessStatus::Spawning { pid } => (
                    ProcessEventKind::Spawned,
                    *pid,
                    Some(serde_json::json!({ "stage": "spawning", "pid": pid })),
                ),
                ProcessStatus::Running { pid } => (
                    ProcessEventKind::Spawned,
                    *pid,
                    Some(serde_json::json!({ "stage": "running", "pid": pid })),
                ),
                ProcessStatus::Exited(code) => (
                    ProcessEventKind::Exited,
                    0,
                    Some(serde_json::json!({ "code": code })),
                ),
                ProcessStatus::Killed { signal } => (
                    ProcessEventKind::Killed,
                    0,
                    Some(serde_json::json!({ "signal": signal })),
                ),
                ProcessStatus::Failed(msg) => (
                    ProcessEventKind::Failed,
                    0,
                    Some(serde_json::json!({ "error": msg })),
                ),
            };
            self.dispatch_event(id, kind, pid, data);
        }

        fn on_exited(
            &self,
            _id: ferrum_process_registry::ProcessId,
            _code: Option<i32>,
            _signal: Option<String>,
        ) {
            // Status transition already dispatched the event.
        }
        fn on_failed(&self, _id: ferrum_process_registry::ProcessId, _message: String) {
            // Status transition already dispatched the event.
        }
        async fn on_stdout(&self, id: ferrum_process_registry::ProcessId, line: String) {
            self.dispatch_event(
                id,
                ProcessEventKind::Stdout,
                0,
                Some(serde_json::json!({ "line": line })),
            );
        }
        async fn on_stderr(&self, id: ferrum_process_registry::ProcessId, line: String) {
            self.dispatch_event(
                id,
                ProcessEventKind::Stderr,
                0,
                Some(serde_json::json!({ "line": line })),
            );
        }
        async fn on_stdout_chunk(
            &self,
            id: ferrum_process_registry::ProcessId,
            bytes: Vec<u8>,
            offset_in_stream: u64,
        ) {
            self.dispatch_chunk(id, StreamChannel::Stdout, &bytes, offset_in_stream);
        }
        async fn on_stderr_chunk(
            &self,
            id: ferrum_process_registry::ProcessId,
            bytes: Vec<u8>,
            offset_in_stream: u64,
        ) {
            self.dispatch_chunk(id, StreamChannel::Stderr, &bytes, offset_in_stream);
        }
    }

    registry.register_listener(Arc::new(IpcForwarder::new(Arc::clone(router))));
}

/// Register `proxy:config` invoke command on the router. JS code calls
/// this through the standard `invoke('proxy:config', { ... })` pipeline.
///
/// The wire-format payload is [`ferrum_ipc_protocol::ProxyConfigPayload`]
/// — we translate it to [`ferrum_net::ProxyConfig`] / [`ProxyScope`] / etc.
/// at the boundary so the IPC protocol crate stays free of ferrum-net.
fn register_proxy_commands(
    router: &Arc<FerrumIpcRouter>,
    registry: &Arc<ferrum_net::ProxyRegistry>,
) {
    use ferrum_ipc_protocol::messages::{
        ProxyConfigPayload, ProxyScope as WireScope, ProxySourceKind as WireKind,
    };
    use ferrum_net::{ProxyScope, ProxySourceKind};

    // Reusable closure that performs the actual config install. Kept
    // outside the handler so the handler closure itself doesn't have to
    // capture the `!Send` `ProxyRegistry` (which transitively holds a
    // `boa_engine::Context`).
    fn install_from_payload(
        registry: &Arc<ferrum_net::ProxyRegistry>,
        payload: ProxyConfigPayload,
    ) -> Result<serde_json::Value, serde_json::Value> {
        let scope = match payload.scope {
            WireScope::Call => ProxyScope::Call,
            WireScope::Window => ProxyScope::Window,
            WireScope::App => ProxyScope::App,
            WireScope::Global => ProxyScope::Global,
        };
        let kind = match payload.kind {
            WireKind::Off => ProxySourceKind::Off,
            WireKind::Manual => ProxySourceKind::Manual,
            WireKind::System => ProxySourceKind::System,
            WireKind::Wpad => ProxySourceKind::Wpad,
            WireKind::Pac => ProxySourceKind::Pac,
            WireKind::Inherited => ProxySourceKind::Inherited,
        };
        let empty = payload.http.is_none()
            && payload.https.is_none()
            && payload.fallback.is_none()
            && payload.pac.is_none();
        if empty && matches!(kind, ProxySourceKind::Off) {
            registry.install(scope, None);
            return Ok(serde_json::json!({
                "ok": true,
                "scope": payload.scope,
                "cleared": true
            }));
        }
        let cfg = ferrum_net::ProxyRegistry::build_config(
            scope,
            payload.scope_id.clone(),
            kind,
            payload.http.clone(),
            payload.https.clone(),
            payload.fallback.clone(),
            payload.no_proxy.clone(),
        )
        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
        if let Some(pac_src) = payload.pac.as_deref() {
            registry.install_pac_source(Some(pac_src.to_string()));
        }
        registry.install(scope, Some(cfg));
        Ok(serde_json::json!({ "ok": true, "scope": payload.scope }))
    }

    let registry_arc = Arc::clone(registry);
    let handler = move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
        let payload: ProxyConfigPayload = serde_json::from_value(args)
            .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
        install_from_payload(&registry_arc, payload)
    };

    // The router's register_command is async. We register synchronously by
    // spinning up a short-lived runtime — `register_proxy_commands` is
    // always called during bootstrap, before any other runtime is up.
    let router_for_register = Arc::clone(router);

    router_for_register.register_command("proxy:config".to_string(), handler)
}

/// Register `config:get`, `config:set`, `config:remove`, `config:reset`,
/// `secret:get`, `secret:set`, and `secret:delete` invoke commands on the
/// router. Each one translates a wire-format payload into the equivalent
/// [`ferrum_config`] call and returns the result as JSON.
///
/// We intentionally keep the handler synchronous: the registry operations
/// are all in-memory + small fsyncs, so we don't need an async runtime
/// per command.
fn register_config_commands(
    router: &Arc<FerrumIpcRouter>,
    config_store: &Arc<ferrum_config::ConfigStore>,
    secret_store: &Arc<ferrum_config::SecretStore>,
) {
    use ferrum_config::Scope;
    use ferrum_ipc_protocol::messages::{
        ConfigOp, ConfigPayload, ConfigScope as WireScope, SecretOp, SecretPayload,
    };

    fn wire_to_scope(w: WireScope) -> Scope {
        match w {
            WireScope::Window { label } => Scope::Window { label },
            WireScope::App => Scope::App,
            WireScope::Global => Scope::Global,
            WireScope::WindowState => Scope::WindowState,
        }
    }

    let config_store_a = Arc::clone(config_store);
    let config_handler =
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let payload: ConfigPayload = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let scope = wire_to_scope(payload.scope);
            match payload.op {
                ConfigOp::Get => {
                    let path = payload
                        .path
                        .as_deref()
                        .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
                    match config_store_a.get(&scope, path) {
                        Some(v) => Ok(serde_json::json!({ "ok": true, "value": v })),
                        None => Err(serde_json::json!({
                            "err": format!("not found: {path}")
                        })),
                    }
                }
                ConfigOp::Set => {
                    let path = payload
                        .path
                        .clone()
                        .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
                    let value = payload
                        .value
                        .clone()
                        .ok_or_else(|| serde_json::json!({ "err": "missing value" }))?;
                    config_store_a
                        .set(scope, path, value)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
                ConfigOp::Remove => {
                    let path = payload
                        .path
                        .as_deref()
                        .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
                    config_store_a
                        .remove(scope, path)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
                ConfigOp::Reset => {
                    config_store_a
                        .reset(scope)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
            }
        };

    let secret_store_a = Arc::clone(secret_store);
    let secret_handler =
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let payload: SecretPayload = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            match payload.op {
                SecretOp::Get => match secret_store_a.get(&payload.key) {
                    Ok(s) => Ok(serde_json::json!({ "ok": true, "value": s })),
                    Err(ferrum_config::SecretError::NotFound(_)) => {
                        Err(serde_json::json!({ "err": "not found" }))
                    }
                    Err(e) => Err(serde_json::json!({ "err": format!("{e}") })),
                },
                SecretOp::Set => {
                    let v = payload
                        .value
                        .as_deref()
                        .ok_or_else(|| serde_json::json!({ "err": "missing value" }))?;
                    secret_store_a
                        .set(&payload.key, v)
                        .map_err(|e| serde_json::json!({ "err": format!("{e}") }))?;
                    Ok(serde_json::json!({ "ok": true }))
                }
                SecretOp::Delete => match secret_store_a.delete(&payload.key) {
                    Ok(()) => Ok(serde_json::json!({ "ok": true })),
                    Err(ferrum_config::SecretError::NotFound(_)) => {
                        Err(serde_json::json!({ "err": "not found" }))
                    }
                    Err(e) => Err(serde_json::json!({ "err": format!("{e}") })),
                },
            }
        };

    let router_for_register = Arc::clone(router);

    router_for_register.register_command("config:exec".to_string(), config_handler);
    router_for_register.register_command("secret:exec".to_string(), secret_handler);
}

/// Register `fs:watch` and `fs:unwatch` invoke commands on the
/// router. Handlers are synchronous because `notify::recommended_watcher`
/// only needs to construct the watcher object; the actual event
/// delivery happens on notify's own background thread.
///
/// Both handlers validate inputs and surface errors as `{ "err": "..." }`
/// JSON values (matching the rest of the `register_*` handlers in this
/// module) — capability gating is enforced at the [`ferrum_api`] layer
/// via the `gated_invoke_handler` builder, since permission identifiers
/// live in app config and we want the same deny-overrides-allow path
/// as `fs:write` (P-05).
fn register_fs_commands(
    router: &Arc<FerrumIpcRouter>,
    fs_watchers: &Arc<fs_watcher::FsWatcherRegistry>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    let r = Arc::clone(router);
    let w = Arc::clone(fs_watchers);
    let e = Arc::clone(enforcer);
    router.register_command("fs:watch".to_string(), move |args: serde_json::Value| {
        let path_str = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing string field 'path'" }))?;
        if !e.verify_path_permission("fs:watch", path_str)
            && !e.verify_path_permission("fs:read", path_str)
        {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path_str) }),
            );
        }
        let recursive = args
            .get("recursive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let path = std::path::PathBuf::from(path_str);
        match w.watch(&r, path, recursive) {
            Ok(id) => Ok(serde_json::json!({ "ok": { "id": id } })),
            Err(e) => Err(serde_json::json!({ "err": e })),
        }
    });

    let w = Arc::clone(fs_watchers);
    router.register_command("fs:unwatch".to_string(), move |args: serde_json::Value| {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing string field 'id'" }))?;
        match w.unwatch(id) {
            Ok(()) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:read-text".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::read_to_string(&expanded) {
            Ok(body) => Ok(serde_json::json!({ "ok": true, "body": body })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:read-bytes".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::read(&expanded) {
            Ok(bytes) => {
                use base64::prelude::*;
                Ok(serde_json::json!({ "ok": true, "bytes": BASE64_STANDARD.encode(&bytes) }))
            }
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:write-text".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing content" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        if let Some(parent) = std::path::Path::new(&expanded).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&expanded, content.as_bytes()) {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:write-bytes".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        let bytes_b64 = args
            .get("bytes")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing bytes" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        use base64::prelude::*;
        let bytes = BASE64_STANDARD
            .decode(bytes_b64)
            .map_err(|e| serde_json::json!({ "err": format!("invalid base64: {}", e) }))?;
        let expanded = crate::host::enforcer::expand_variables(path);
        if let Some(parent) = std::path::Path::new(&expanded).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&expanded, bytes) {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:list-dir".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::read_dir(&expanded) {
            Ok(rd) => {
                let mut out = Vec::new();
                for ent in rd.filter_map(|e| e.ok()) {
                    let meta = ent.metadata().ok();
                    out.push(serde_json::json!({
                        "name": ent.file_name().to_string_lossy().into_owned(),
                        "path": ent.path().to_string_lossy().into_owned(),
                        "is_dir": meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                        "is_file": meta.as_ref().map(|m| m.is_file()).unwrap_or(false),
                        "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    }));
                }
                out.sort_by(|a, b| a["name"].as_str().unwrap().cmp(b["name"].as_str().unwrap()));
                Ok(serde_json::json!({ "ok": true, "entries": out }))
            }
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:stat".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::metadata(&expanded) {
            Ok(meta) => Ok(serde_json::json!({
                "ok": true,
                "stat": {
                    "path": path,
                    "is_dir": meta.is_dir(),
                    "is_file": meta.is_file(),
                    "size": meta.len(),
                }
            })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:mkdir".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        match std::fs::create_dir_all(&expanded) {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:remove".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:write", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        let path_obj = std::path::Path::new(&expanded);
        let res = if path_obj.is_dir() {
            std::fs::remove_dir_all(path_obj)
        } else {
            std::fs::remove_file(path_obj)
        };
        match res {
            Ok(_) => Ok(serde_json::json!({ "ok": true })),
            Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
        }
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:exists".to_string(), move |args| {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing path" }))?;
        if !e.verify_path_permission("fs:read", path) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", path) }),
            );
        }
        let expanded = crate::host::enforcer::expand_variables(path);
        Ok(serde_json::json!({ "ok": true, "exists": std::path::Path::new(&expanded).exists() }))
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:rename".to_string(), move |args| {
        let from = args
            .get("from")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing from" }))?;
        let to = args
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing to" }))?;
        if !e.verify_path_permission("fs:write", from) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", from) }),
            );
        }
        if !e.verify_path_permission("fs:write", to) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", to) }),
            );
        }
        let expanded_from = crate::host::enforcer::expand_variables(from);
        let expanded_to = crate::host::enforcer::expand_variables(to);
        if let Some(parent) = std::path::Path::new(&expanded_to).parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
        }
        std::fs::rename(&expanded_from, &expanded_to)
            .map(|_| serde_json::json!({ "ok": true }))
            .map_err(|e| serde_json::json!({ "err": e.to_string() }))
    });

    let e = Arc::clone(enforcer);
    router.register_command("fs:copy".to_string(), move |args| {
        let from = args
            .get("from")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing from" }))?;
        let to = args
            .get("to")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "missing to" }))?;
        if !e.verify_path_permission("fs:read", from) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", from) }),
            );
        }
        if !e.verify_path_permission("fs:write", to) {
            return Err(
                serde_json::json!({ "err": format!("Permission denied for path: {}", to) }),
            );
        }
        let expanded_from = crate::host::enforcer::expand_variables(from);
        let expanded_to = crate::host::enforcer::expand_variables(to);
        let source = std::path::Path::new(&expanded_from);
        if source.is_dir() {
            return Err(serde_json::json!({ "err": "fs:copy only supports files" }));
        }
        if let Some(parent) = std::path::Path::new(&expanded_to).parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
        }
        std::fs::copy(source, &expanded_to)
            .map(|bytes| serde_json::json!({ "ok": true, "bytes": bytes }))
            .map_err(|e| serde_json::json!({ "err": e.to_string() }))
    });
}

fn register_font_commands(router: &Arc<FerrumIpcRouter>) {
    router.register_command("font:load".to_string(), move |args: serde_json::Value| {
        let path = args
            .get("path")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| serde_json::json!({ "err": "missing font path" }))?;
        let url =
            resolve_bundle_font_url(path).map_err(|error| serde_json::json!({ "err": error }))?;
        Ok(serde_json::json!({ "ok": true, "url": url }))
    });
}

fn resolve_bundle_font_url(path: &str) -> Result<String, String> {
    let asset_root = std::env::var_os("FERRUM_BUNDLE_ASSET_ROOT")
        .ok_or_else(|| "bundle asset root is unavailable".to_string())?;
    let asset_base = std::env::var("FERRUM_FONT_ASSET_BASE")
        .map_err(|_| "bundle asset transport is unavailable".to_string())?;
    resolve_bundle_font_url_from(path, std::path::Path::new(&asset_root), &asset_base)
}

fn resolve_bundle_font_url_from(
    path: &str,
    asset_root: &std::path::Path,
    asset_base: &str,
) -> Result<String, String> {
    use std::path::{Component, Path};

    let relative = Path::new(path.trim_start_matches('/'));
    if path.trim().is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("font path must be a relative bundle path".to_string());
    }

    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "font path must end in .woff2 or .ttf".to_string())?;
    if !matches!(extension.as_str(), "woff2" | "ttf") {
        return Err("only .woff2 and .ttf bundle fonts are supported".to_string());
    }

    let encoded_path = relative
        .components()
        .map(|component| match component {
            Component::Normal(segment) => Ok(percent_encoding::utf8_percent_encode(
                segment
                    .to_str()
                    .ok_or_else(|| "font path must be valid UTF-8".to_string())?,
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string()),
            _ => Err("font path must be a relative bundle path".to_string()),
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("/");

    let root = asset_root
        .canonicalize()
        .map_err(|error| format!("bundle asset root is unavailable: {error}"))?;
    let candidate = root.join(relative);
    let canonical = candidate
        .canonicalize()
        .map_err(|_| format!("bundle font not found: {path}"))?;
    if !canonical.starts_with(&root) || !canonical.is_file() {
        return Err(format!("bundle font not found: {path}"));
    }
    Ok(format!(
        "{}/{encoded_path}",
        asset_base.trim_end_matches('/')
    ))
}

fn register_plugin_commands(
    router: &Arc<FerrumIpcRouter>,
    plugin_workers: Arc<parking_lot::Mutex<std::collections::HashMap<String, u32>>>,
) {
    let workers = Arc::clone(&plugin_workers);
    router.register_command("plugin:list".to_string(), move |_args| {
        let guard = workers.lock();
        let list: Vec<serde_json::Value> = guard
            .iter()
            .map(|(id, pid)| {
                serde_json::json!({
                    "id": id,
                    "pid": pid,
                })
            })
            .collect();
        Ok(serde_json::json!(list))
    });

    let r_kill = Arc::clone(router);
    router.register_command("plugin:kill".to_string(), move |args| {
        let plugin_id = args
            .get("plugin_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| serde_json::json!({ "err": "plugin:kill requires { plugin_id }" }))?;

        let kill_payload = ferrum_ipc_protocol::messages::PluginKillPayload {
            plugin_id: plugin_id.to_string(),
        };
        let payload_bytes = serde_json::to_vec(&kill_payload).map_err(
            |e| serde_json::json!({ "err": format!("failed to serialize PluginKillPayload: {e}") }),
        )?;
        let header = ferrum_ipc_protocol::messages::MessageHeader::new(
            ferrum_ipc_protocol::messages::MessageType::PluginKill,
            0,
            0,
            0,
            payload_bytes.len() as u32,
        );

        let r_disp = Arc::clone(&r_kill);
        tokio::spawn(async move {
            let _ = r_disp
                .dispatch_packet(
                    crate::ipc::ProcessIdentity::PluginBroker,
                    &header,
                    &payload_bytes,
                )
                .await;
        });

        Ok(serde_json::json!({ "ok": true, "plugin_id": plugin_id }))
    });
}

/// Subscribe to the [`ConfigStore`]'s change list and forward every event
/// as a `MessageType::ConfigChanged` packet to the App process. The App
/// translates the packet into a `ferrum-config-changed` CustomEvent on
/// every WebView.
fn install_config_change_forwarder(
    router: &Arc<FerrumIpcRouter>,
    config_store: &Arc<ferrum_config::ConfigStore>,
) {
    use ferrum_config::{ConfigChange, ConfigChangeOrigin, Scope};
    use ferrum_ipc_protocol::messages::{
        ConfigChangeWireOrigin, ConfigChangedPayload, ConfigScope as WireScope, MessageHeader,
        MessageType,
    };

    fn wire_scope(s: &Scope) -> WireScope {
        match s {
            Scope::Window { label } => WireScope::Window {
                label: label.clone(),
            },
            Scope::App => WireScope::App,
            Scope::Global => WireScope::Global,
            Scope::WindowState => WireScope::WindowState,
        }
    }

    let router = Arc::clone(router);
    config_store.on_change(move |change: ConfigChange| {
        let origin = match change.origin {
            ConfigChangeOrigin::Memory => ConfigChangeWireOrigin::Memory,
            ConfigChangeOrigin::Disk => ConfigChangeWireOrigin::Disk,
        };
        let payload = ConfigChangedPayload {
            scope: wire_scope(&change.scope),
            path: change.path,
            value: change.value,
            origin,
        };
        let body = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(_) => return,
        };
        let header = MessageHeader::new(MessageType::ConfigChanged, 0, 0, 0, body.len() as u32);
        let router = Arc::clone(&router);
        tokio::spawn(async move {
            use crate::ipc::ProcessIdentity;
            let _ = router.dispatch_packet(ProcessIdentity::App, &header, &body);
        });
    });
}

// ── OS bridge wiring (notifications, dialogs, clipboard) ─────────────────

impl FerrumEngineCore {
    /// Access the OS-bridge layer. The returned `Arc` is shared with
    /// the IPC handlers registered during bootstrap.
    pub fn os_services(&self) -> Arc<ferrum_os::OsServices> {
        Arc::clone(&self.os_services)
    }

    /// Access the SHM segment registry. The returned `Arc` is shared
    /// with the IPC handlers registered during bootstrap.
    pub fn shm_registry(&self) -> Arc<ferrum_shm_bridge::ShmRegistry> {
        Arc::clone(&self.shm_registry)
    }

    /// Access the file-watcher registry. The returned `Arc` is shared
    /// with the IPC handlers registered during bootstrap so JS can
    /// subscribe to filesystem changes via `fs:watch` / `fs:unwatch`.
    pub fn fs_watchers(&self) -> Arc<fs_watcher::FsWatcherRegistry> {
        Arc::clone(&self.fs_watchers)
    }
}

/// Register all `os:notification:*`, `os:dialog:*`, `os:clipboard:*`,
/// `os:platform`, `os:arch`, `os:hostname`, `os:homedir`, `os:tmpdir`,
/// `os:cpus`, `os:type`, `os:release`, `os:totalmem`, `os:freemem`,
/// `os:uptime`, and `os:env:read` invoke commands on the router.
/// Handlers are synchronous because every underlying native API is
/// synchronous — we keep them on a short-lived current-thread Tokio
/// runtime to satisfy the `register_command` async API.
fn register_os_commands(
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

/// Register `shell:open-url`, `shell:open-path`, and `shell:show-in-folder` invoke commands.
fn register_shell_commands(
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

/// Register all `shm:*` invoke commands. Each handler is synchronous —
/// `ShmRegistry` is `Send + Sync` and backed by `DashMap`, so there's no
/// need for an async hop. We do still need a short-lived current-thread
/// tokio runtime to satisfy the router's async `register_command` API,
/// matching the `register_os_commands` / `register_proxy_commands`
/// pattern.
fn register_shm_commands(router: &Arc<FerrumIpcRouter>, shm: &Arc<ferrum_shm_bridge::ShmRegistry>) {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use ferrum_ipc_protocol::messages::{
        ShmAllocRequest, ShmAttachRequest, ShmFreeRequest, ShmReadRequest, ShmWriteRequest,
    };

    fn err(e: impl std::fmt::Display) -> serde_json::Value {
        serde_json::json!({ "err": format!("{e}") })
    }

    let shm_for_handlers = Arc::clone(shm);

    // ── shm:alloc ──
    let alloc_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmAllocRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let h = s.alloc(req.byte_len).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "id": h.id,
                "byte_len": h.byte_len,
                "owner_pid": h.owner_pid,
            }))
        }
    };

    // ── shm:attach ──
    let attach_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmAttachRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let h = s.attach(&req.id).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "id": h.id,
                "byte_len": h.byte_len,
                "owner_pid": h.owner_pid,
            }))
        }
    };

    // ── shm:write ──
    let write_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmWriteRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let bytes = BASE64
                .decode(req.data_b64.as_bytes())
                .map_err(|e| err(format!("base64 decode: {e}")))?;
            s.write(&req.id, req.offset, &bytes).map_err(err)?;
            Ok(serde_json::json!({ "ok": true, "wrote": bytes.len() }))
        }
    };

    // ── shm:read ──
    let read_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmReadRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let bytes = s.read(&req.id, req.offset, req.len).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "data_b64": BASE64.encode(&bytes),
            }))
        }
    };

    // ── shm:free ──
    let free_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: ShmFreeRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            s.free(&req.id).map_err(err)?;
            Ok(serde_json::json!({ "ok": true }))
        }
    };

    // ── shm:share (re-share an existing handle without re-allocating) ──
    let share_handler = {
        let s = Arc::clone(&shm_for_handlers);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            // The wire payload reuses `ShmAttachRequest` because both
            // share the same single `id` field.
            let req: ShmAttachRequest =
                serde_json::from_value(args).map_err(|e| err(format!("bad payload: {e}")))?;
            let meta = s.share(&req.id).map_err(err)?;
            Ok(serde_json::json!({
                "ok": true,
                "id": meta.id,
                "byte_len": meta.byte_len,
                "owner_pid": meta.owner_pid,
                "version": meta.version,
            }))
        }
    };

    let router_for_register = Arc::clone(router);

    router_for_register.register_command("shm:alloc".into(), alloc_handler);
    router_for_register.register_command("shm:attach".into(), attach_handler);
    router_for_register.register_command("shm:write".into(), write_handler);
    router_for_register.register_command("shm:read".into(), read_handler);
    router_for_register.register_command("shm:free".into(), free_handler);
    router_for_register.register_command("shm:share".into(), share_handler);
}

fn translate_open_file_opts(
    req: &ferrum_ipc_protocol::messages::DialogOpenFileRequest,
) -> ferrum_os::OpenFileOpts {
    ferrum_os::OpenFileOpts {
        title: req.title.clone(),
        initial_directory: req.initial_dir.as_deref().map(std::path::PathBuf::from),
        initial_file_name: req.initial_file.clone(),
        filters: req.filters.iter().map(translate_filter).collect(),
    }
}

fn translate_filter(f: &ferrum_ipc_protocol::messages::DialogFilter) -> ferrum_os::DialogFilter {
    ferrum_os::DialogFilter {
        name: f.name.clone(),
        extensions: f.extensions.clone(),
    }
}

/// Drain notification events from the service and forward each one as
/// a `MessageType::NotificationEvent` packet to the App process. The
/// App process's `dispatch_packet_to_webview` translates the packet
/// into a `ferrum-notification-event` CustomEvent.
fn install_notification_event_forwarder(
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
                    let _ = router.dispatch_packet(ProcessIdentity::App, &header, &body);
                });
            }
        })
        .expect("spawn notification forwarder");
}

// ── Single-instance event forwarder ─────────────────────────────────

/// Drains the primary-side [`ferrum_single_instance::Primary`]
/// receiver and republishes each [`SingleInstanceEvent`] as an IPC
/// packet to the App process. The App process's
/// `dispatch_packet_to_webview` translates them into
/// `ferrum-deeplink` / `ferrum-secondary-instance` CustomEvents on
/// every WebView.
///
/// Spawns a dedicated OS thread because the receiver is a
/// `crossbeam_channel` (sync); the router is async. We do the
/// router hop on a Tokio task and yield back to the recv loop so
/// no single event can stall the pump.
pub fn spawn_single_instance_forwarder(
    router: Arc<FerrumIpcRouter>,
    primary: ferrum_single_instance::Primary,
) {
    use ferrum_ipc_protocol::messages::{
        DeepLinkEventPayload, DeepLinkOrigin, MessageHeader, MessageType, SecondaryInstancePayload,
    };

    std::thread::Builder::new()
        .name("ferrum-single-instance-forwarder".into())
        .spawn(move || {
            while let Ok(event) = primary.recv() {
                match event {
                    ferrum_single_instance::SingleInstanceEvent::SecondaryLaunched {
                        from_pid,
                        argv,
                        deep_links,
                    } => {
                        // Two packets: one "secondary-instance"
                        // event (always fires) and one
                        // "deep-link" event (only when URLs were
                        // actually forwarded). The JS shim listens
                        // to both.
                        if !deep_links.is_empty() {
                            let dl_payload = DeepLinkEventPayload {
                                urls: deep_links.clone(),
                                origin: DeepLinkOrigin::SecondaryInstance,
                                argv: argv.clone(),
                            };
                            if let Ok(body) = serde_json::to_vec(&dl_payload) {
                                let header = MessageHeader::new(
                                    MessageType::DeepLinkEvent,
                                    0,
                                    0,
                                    0,
                                    body.len() as u32,
                                );
                                let r = Arc::clone(&router);
                                tokio::spawn(async move {
                                    use crate::ipc::ProcessIdentity;
                                    let _ = r.dispatch_packet(ProcessIdentity::App, &header, &body);
                                });
                            }
                        }
                        let si_payload = SecondaryInstancePayload {
                            from_pid,
                            argv: argv.clone(),
                            launched_at_ms: now_ms(),
                        };
                        if let Ok(body) = serde_json::to_vec(&si_payload) {
                            let header = MessageHeader::new(
                                MessageType::SecondaryInstance,
                                0,
                                0,
                                0,
                                body.len() as u32,
                            );
                            let r = Arc::clone(&router);
                            tokio::spawn(async move {
                                use crate::ipc::ProcessIdentity;
                                let _ = r.dispatch_packet(ProcessIdentity::App, &header, &body);
                            });
                        }
                    }
                }
            }
        })
        .expect("spawn single-instance forwarder");
}

/// Forward the cold-start deep links (i.e. URLs that appeared in the
/// primary's own `argv`) as `DeepLinkEvent` packets. Called once
/// during `App::run` so the JS shim sees them on initial page load.
pub fn forward_cold_start_deep_links(
    router: Arc<FerrumIpcRouter>,
    urls: Vec<String>,
    argv: Vec<String>,
) {
    use ferrum_ipc_protocol::messages::{
        DeepLinkEventPayload, DeepLinkOrigin, MessageHeader, MessageType,
    };
    if urls.is_empty() {
        return;
    }
    let payload = DeepLinkEventPayload {
        urls,
        origin: DeepLinkOrigin::ColdStart,
        argv,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let header = MessageHeader::new(MessageType::DeepLinkEvent, 0, 0, 0, body.len() as u32);
    let r = Arc::clone(&router);
    tokio::spawn(async move {
        use crate::ipc::ProcessIdentity;
        let _ = r
            .dispatch_packet(ProcessIdentity::App, &header, &body)
            .await;
    });
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ── Auto-updater wiring ─────────────────────────────────────────────

use ferrum_ipc_protocol::messages::{
    MessageHeader, MessageType, UpdateAvailablePayload, UpdateProgressPayload,
};

/// Register `updater:check`, `updater:download`, `updater:apply`,
/// `updater:cancel` invoke commands on the router.
///
/// `cfg` is the value loaded from `ferrum.config.json -> updater`; if
/// `None`, the handlers still register but always respond
/// `{ ok: null, err: "updater disabled" }`.
///
/// `process_registry` is consulted so the updater can ensure no
/// tracked processes are running while a swap is in flight.
fn register_updater_commands(
    router: &Arc<FerrumIpcRouter>,
    updater: &Arc<ferrum_updater::UpdaterRuntime>,
    cfg: Option<ferrum_updater::UpdaterConfig>,
    process_registry: Arc<ferrum_process_registry::ProcessRegistry>,
) {
    use ferrum_ipc_protocol::messages::{
        UpdateApplyRequest, UpdateCancelRequest, UpdateCheckRequest, UpdateDownloadRequest,
        UpdateManifestWire, UpdateStrategyWire,
    };

    // Translate wire ↔ runtime.
    fn wire_to_strategy(w: Option<UpdateStrategyWire>) -> ferrum_updater::ApplyStrategy {
        match w {
            Some(UpdateStrategyWire::OnLaunch) => ferrum_updater::ApplyStrategy::OnLaunch,
            Some(UpdateStrategyWire::OnQuit) => ferrum_updater::ApplyStrategy::OnQuit,
            Some(UpdateStrategyWire::Manual) => ferrum_updater::ApplyStrategy::Manual,
            None => ferrum_updater::ApplyStrategy::OnQuit,
        }
    }
    fn manifest_wire_to_runtime(w: UpdateManifestWire) -> ferrum_updater::UpdateManifest {
        serde_json::from_value(serde_json::to_value(w).unwrap_or_default())
            .unwrap_or_else(|_| dummy_manifest())
    }
    fn dummy_manifest() -> ferrum_updater::UpdateManifest {
        ferrum_updater::UpdateManifest {
            version: "0.0.0".into(),
            channel: "stable".into(),
            min_supported: "0.0.0".into(),
            signed_url: String::new(),
            signature_algo: "ed25519".into(),
            signature_b64: String::new(),
            sha256: String::new(),
            size_bytes: 0,
            release_notes: String::new(),
            mandatory: false,
            platforms: Vec::new(),
        }
    }

    let cfg_arc: Arc<parking_lot::Mutex<Option<ferrum_updater::UpdaterConfig>>> =
        Arc::new(parking_lot::Mutex::new(cfg));

    let router_for_register = Arc::clone(router);

    let updater_for_check = Arc::clone(updater);
    let cfg_for_check = Arc::clone(&cfg_arc);
    let _process_registry_for_check = Arc::clone(&process_registry);
    let router_for_check_send = Arc::clone(&router_for_register);

    // ── updater:check ──
    let check_handler =
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: UpdateCheckRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let cfg_guard = cfg_for_check.lock();
            let cfg = cfg_guard
                .clone()
                .ok_or_else(|| serde_json::json!({ "err": "updater disabled (no config)" }))?;
            drop(cfg_guard);
            let channel = req.channel.unwrap_or_else(|| cfg.channel.clone());
            let mut run_cfg = cfg.clone();
            run_cfg.channel = channel;
            let proxy = ferrum_net::ProxyRegistry::new()
                .client(Some("updater".to_string()))
                .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
            let current = std::env::var("FERRUMITE_VERSION").unwrap_or_else(|_| "0.0.0".into());
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| serde_json::json!({ "err": e.to_string() }))?;
            let manifest = rt.block_on(async {
                ferrum_updater::check_for_update(&run_cfg, &current, &proxy).await
            });
            match manifest {
                Ok(Some(m)) => {
                    updater_for_check.store_manifest(m.clone(), run_cfg.auto_apply);
                    let wire: UpdateManifestWire =
                        serde_json::from_value(serde_json::to_value(&m).unwrap_or_default())
                            .unwrap_or_else(|_| UpdateManifestWire {
                                version: m.version.clone(),
                                channel: m.channel.clone(),
                                min_supported: m.min_supported.clone(),
                                signed_url: m.signed_url.clone(),
                                signature_algo: m.signature_algo.clone(),
                                signature_b64: m.signature_b64.clone(),
                                sha256: m.sha256.clone(),
                                size_bytes: m.size_bytes,
                                release_notes: m.release_notes.clone(),
                                mandatory: m.mandatory,
                            });
                    let payload = UpdateAvailablePayload {
                        manifest: wire,
                        current_supported: true,
                    };
                    let body = match serde_json::to_vec(&payload) {
                        Ok(b) => b,
                        Err(e) => return Err(serde_json::json!({ "err": e.to_string() })),
                    };
                    let header = MessageHeader::new(
                        MessageType::UpdateAvailable,
                        0,
                        0,
                        0,
                        body.len() as u32,
                    );
                    let router = Arc::clone(&router_for_check_send);
                    std::thread::spawn(move || {
                        let rt = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap();
                        rt.block_on(async move {
                            use crate::ipc::ProcessIdentity;
                            let _ = router.dispatch_packet(ProcessIdentity::App, &header, &body);
                        });
                    });
                    Ok(serde_json::json!({ "ok": true, "available": true }))
                }
                Ok(None) => Ok(serde_json::json!({ "ok": true, "available": false })),
                Err(e) => Err(serde_json::json!({ "err": e.to_string() })),
            }
        };

    // ── updater:download ──
    let download_handler = {
        let updater = Arc::clone(updater);
        let cfg_lock = Arc::clone(&cfg_arc);
        let process_registry = Arc::clone(&process_registry);
        let router_for_progress = Arc::clone(&router_for_register);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: UpdateDownloadRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let manifest = manifest_wire_to_runtime(req.manifest);
            let strategy = wire_to_strategy(req.strategy);
            let cfg = {
                let g = cfg_lock.lock();
                g.clone()
            }
            .ok_or_else(|| serde_json::json!({ "err": "updater disabled" }))?;
            updater.store_manifest(manifest.clone(), strategy);
            updater.reset_cancel();
            let app_dir = updater.app_dir();
            // Spawn a worker thread that streams the download.
            // The progress forwarder (installed by
            // `install_updater_progress_forwarder`) picks up the
            // events via the `UpdateProgressEvent` callback the
            // forwarder publishes on.
            let updater_clone = Arc::clone(&updater);
            let cfg_clone = cfg.clone();
            let router_clone = Arc::clone(&router_for_progress);
            let process_registry_clone = Arc::clone(&process_registry);
            std::thread::Builder::new()
                .name("ferrum-updater-download".into())
                .spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap();
                    rt.block_on(async move {
                        run_download(
                            manifest,
                            cfg_clone,
                            app_dir,
                            updater_clone,
                            router_clone,
                            process_registry_clone,
                            strategy,
                        )
                        .await;
                    });
                })
                .map_err(|e| serde_json::json!({ "err": format!("spawn: {e}") }))?;
            Ok(serde_json::json!({ "ok": true, "phase": "downloading" }))
        }
    };

    // ── updater:apply ──
    let apply_handler = {
        let updater = Arc::clone(updater);
        move |args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let req: UpdateApplyRequest = serde_json::from_value(args)
                .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;
            let (_manifest, _default_strategy) = updater
                .take_manifest()
                .ok_or_else(|| serde_json::json!({ "err": "no staged manifest" }))?;
            // Use the requested strategy if provided, otherwise the
            // strategy the manifest was downloaded with.
            let chosen_label: &'static str = match req.strategy {
                Some(UpdateStrategyWire::OnLaunch) => "on-launch",
                Some(UpdateStrategyWire::OnQuit) => "on-quit",
                Some(UpdateStrategyWire::Manual) => "manual",
                None => "on-quit",
            };
            // The actual `apply_update` step is performed by the
            // background `run_download` flow; the JS layer treats
            // this command as "acknowledge the swap". We publish a
            // progress event so the App knows to surface a toast.
            let _ = chosen_label;
            Ok(serde_json::json!({
                "ok": true,
                "phase": "swapping",
                "strategy": chosen_label,
            }))
        }
    };

    // ── updater:cancel ──
    let cancel_handler = {
        let updater = Arc::clone(updater);
        move |_args: serde_json::Value| -> Result<serde_json::Value, serde_json::Value> {
            let _: UpdateCancelRequest =
                serde_json::from_value(_args).unwrap_or(UpdateCancelRequest);
            updater.request_cancel();
            Ok(serde_json::json!({ "ok": true, "cancelled": true }))
        }
    };

    router_for_register.register_command("updater:check".into(), check_handler);
    router_for_register.register_command("updater:download".into(), download_handler);
    router_for_register.register_command("updater:apply".into(), apply_handler);
    router_for_register.register_command("updater:cancel".into(), cancel_handler);
}

#[allow(clippy::too_many_arguments)]
async fn run_download(
    manifest: ferrum_updater::UpdateManifest,
    _cfg: ferrum_updater::UpdaterConfig,
    app_dir: std::path::PathBuf,
    runtime: Arc<ferrum_updater::UpdaterRuntime>,
    router: Arc<FerrumIpcRouter>,
    process_registry: Arc<ferrum_process_registry::ProcessRegistry>,
    strategy: ferrum_updater::ApplyStrategy,
) {
    let proxy = match ferrum_net::ProxyRegistry::new().client(Some("updater".to_string())) {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("proxy client: {e}");
            publish_progress_blocking(&router, "failed", 0, 0, manifest.size_bytes, Some(msg));
            return;
        }
    };
    // Build a sink that updates the runtime state and publishes
    // progress packets to the App.
    let router_for_sink = Arc::clone(&router);
    let runtime_for_sink = Arc::clone(&runtime);
    let manifest_size = manifest.size_bytes;
    let sink = ferrum_updater::CallbackSink::new(move |evt| {
        use ferrum_updater::UpdateProgressEvent;
        match evt {
            UpdateProgressEvent::Phase(phase, note) => {
                let phase_str = match phase {
                    ferrum_updater::UpdatePhase::Checking => "checking",
                    ferrum_updater::UpdatePhase::Downloading => "downloading",
                    ferrum_updater::UpdatePhase::Verifying => "verifying",
                    ferrum_updater::UpdatePhase::Swapping => "swapping",
                    ferrum_updater::UpdatePhase::WaitingForRestart => "waiting-for-restart",
                    ferrum_updater::UpdatePhase::AwaitingGoodBoot => "awaiting-good-boot",
                    ferrum_updater::UpdatePhase::RollingBack => "rolling-back",
                    ferrum_updater::UpdatePhase::Done => "done",
                    ferrum_updater::UpdatePhase::Failed => "failed",
                };
                let percent = match phase {
                    ferrum_updater::UpdatePhase::Done | ferrum_updater::UpdatePhase::Failed => 100,
                    _ => 0,
                };
                publish_progress_blocking(
                    &router_for_sink,
                    phase_str,
                    percent,
                    0,
                    manifest_size,
                    Some(note),
                );
                // `Done` is informational; the streaming loop has
                // already exited by the time the sink fires for the
                // final phase, so there's nothing to cancel here.
                let _ = runtime_for_sink;
            }
            UpdateProgressEvent::Bytes(downloaded, total) => {
                let percent = if total > 0 {
                    ((downloaded * 100) / total).min(100) as u32
                } else {
                    0
                };
                publish_progress_blocking(
                    &router_for_sink,
                    "downloading",
                    percent,
                    downloaded,
                    total,
                    None,
                );
                if runtime_for_sink.is_cancelled() {
                    // The streaming download loop will see this on
                    // its next chunk and exit. We can't poison the
                    // future from inside the sink, so we just stop
                    // publishing progress here.
                }
            }
            UpdateProgressEvent::Failed(msg) => {
                publish_progress_blocking(
                    &router_for_sink,
                    "failed",
                    0,
                    0,
                    manifest_size,
                    Some(msg),
                );
            }
        }
    });

    let outcome = ferrum_updater::download_bundle(&manifest, &app_dir, &proxy, &sink).await;
    let outcome = match outcome {
        // P-19: use the high-level helper so the swap also registers
        // the pending boot in the rollback registry (so a crashloop
        // can trigger an auto-revert on the next launch).
        Ok(_) => {
            ferrum_updater::apply_update_with_rollback_handshake(&manifest, &app_dir, &sink).await
        }
        Err(e) => Err(e),
    };
    match outcome {
        Ok(_) => {
            publish_progress_blocking(
                &router,
                "waiting-for-restart",
                100,
                manifest_size,
                manifest_size,
                Some(format!("strategy={:?}", strategy)),
            );
            // P-19: surface the swap to JS as an UpdateApplied packet
            // so the App process can show a "restart pending" toast
            // (or restart now, depending on the strategy).
            publish_update_applied(&router, &manifest.version, strategy);
            let _ = process_registry;
        }
        Err(e) => {
            // P-19: clean up the half-staged directory so the next
            // attempt starts fresh.
            ferrum_updater::cleanup_staging(&app_dir);
            publish_progress_blocking(
                &router,
                "failed",
                0,
                0,
                manifest.size_bytes,
                Some(e.to_string()),
            );
        }
    }
}

/// Fire-and-block `UpdateProgress` packet to the App process. Used
/// from synchronous contexts (the per-chunk `ProgressSink` callback
/// and the post-download tail of `run_download`). Builds a transient
/// current-thread tokio runtime and blocks on it; the cost is one
/// thread per call, which is acceptable for the low rate of progress
/// events the updater produces (a handful per second at most).
fn publish_progress_blocking(
    router: &FerrumIpcRouter,
    phase: &str,
    percent: u32,
    downloaded: u64,
    total: u64,
    note: Option<String>,
) {
    let payload = UpdateProgressPayload {
        phase: phase.into(),
        percent,
        downloaded,
        total,
        note,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let header = MessageHeader::new(MessageType::UpdateProgress, 0, 0, 0, body.len() as u32);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(rt) = rt else { return };
    rt.block_on(async {
        use crate::ipc::ProcessIdentity;
        let _ = router.dispatch_packet(ProcessIdentity::App, &header, &body);
    });
}

/// Forwarder reserved for future expansion. Today the download
/// thread publishes its own `UpdateProgress` packets directly via
/// `publish_progress`; this function exists so the lifetime of the
/// updater can be wired in a way consistent with the rest of the
/// `install_*_forwarder` pattern.
fn install_updater_progress_forwarder(
    _router: &Arc<FerrumIpcRouter>,
    _updater: &Arc<ferrum_updater::UpdaterRuntime>,
) {
    // No-op for now — see `publish_progress` callers.
}

/// On-launch check. Called from `App::run` after the WebView reports
/// its first frame. The behaviour is "best-effort": any network or
/// signature error is logged and swallowed so a broken release
/// server never blocks the user's app from starting.
pub async fn check_for_update_on_launch(
    cfg: &ferrum_updater::UpdaterConfig,
    current_version: &str,
    proxy: &ferrum_net::ProxyClient,
) -> Option<ferrum_updater::UpdateManifest> {
    if !cfg.check_on_launch || cfg.endpoint.is_empty() {
        return None;
    }
    match ferrum_updater::check_for_update(cfg, current_version, proxy).await {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(?e, "on-launch update check failed");
            None
        }
    }
}

/// Public wrapper used by `ferrum-api::App::run`'s on-launch updater
/// flow to publish a `UpdateAvailable` IPC packet to the App
/// process without holding an `Arc<FerrumIpcRouter>`. Takes a
/// reference and builds a transient current-thread runtime.
pub fn publish_update_available(
    router: &FerrumIpcRouter,
    manifest: &ferrum_updater::UpdateManifest,
) {
    use ferrum_ipc_protocol::messages::{UpdateAvailablePayload, UpdateManifestWire};
    let wire = UpdateManifestWire {
        version: manifest.version.clone(),
        channel: manifest.channel.clone(),
        min_supported: manifest.min_supported.clone(),
        signed_url: manifest.signed_url.clone(),
        signature_algo: manifest.signature_algo.clone(),
        signature_b64: manifest.signature_b64.clone(),
        sha256: manifest.sha256.clone(),
        size_bytes: manifest.size_bytes,
        release_notes: manifest.release_notes.clone(),
        mandatory: manifest.mandatory,
    };
    let payload = UpdateAvailablePayload {
        manifest: wire,
        current_supported: true,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let header = MessageHeader::new(MessageType::UpdateAvailable, 0, 0, 0, body.len() as u32);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(rt) = rt else { return };
    rt.block_on(async {
        use crate::ipc::ProcessIdentity;
        let _ = router.dispatch_packet(ProcessIdentity::App, &header, &body);
    });
}

/// Public wrapper for `publish_progress_blocking` so the
/// `ferrum-api::App::run` on-launch updater flow can publish
/// progress without taking ownership of the router.
pub fn publish_update_progress(
    router: &FerrumIpcRouter,
    phase: &str,
    percent: u32,
    downloaded: u64,
    total: u64,
    note: Option<String>,
) {
    publish_progress_blocking(router, phase, percent, downloaded, total, note);
}

/// Fire-and-block `UpdateApplied` packet to the App process. Called
/// after `apply_update_with_rollback_handshake` succeeds so JS knows
/// the new build is staged and ready to activate on the next restart
/// (or immediately, depending on `strategy`). P-19.
pub fn publish_update_applied(
    router: &FerrumIpcRouter,
    new_version: &str,
    strategy: ferrum_updater::ApplyStrategy,
) {
    use ferrum_ipc_protocol::messages::{UpdateAppliedPayload, UpdateStrategyWire};
    let wire_strategy = match strategy {
        ferrum_updater::ApplyStrategy::OnLaunch => UpdateStrategyWire::OnLaunch,
        ferrum_updater::ApplyStrategy::OnQuit => UpdateStrategyWire::OnQuit,
        ferrum_updater::ApplyStrategy::Manual => UpdateStrategyWire::Manual,
    };
    let payload = UpdateAppliedPayload {
        new_version: new_version.to_string(),
        strategy: wire_strategy,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let header = MessageHeader::new(MessageType::UpdateApplied, 0, 0, 0, body.len() as u32);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(rt) = rt else { return };
    rt.block_on(async {
        use crate::ipc::ProcessIdentity;
        let _ = router
            .dispatch_packet(ProcessIdentity::App, &header, &body)
            .await;
    });
}

/// Public wrapper for `run_download` so the `ferrum-api::App::run`
/// on-launch updater flow can spawn the same streaming-download +
/// apply pipeline used by the JS-initiated `updater:download` IPC
/// command.
pub async fn run_updater_download(
    manifest: ferrum_updater::UpdateManifest,
    cfg: ferrum_updater::UpdaterConfig,
    app_dir: std::path::PathBuf,
    runtime: Arc<ferrum_updater::UpdaterRuntime>,
    router: Arc<FerrumIpcRouter>,
    process_registry: Arc<ferrum_process_registry::ProcessRegistry>,
    strategy: ferrum_updater::ApplyStrategy,
) {
    run_download(
        manifest,
        cfg,
        app_dir,
        runtime,
        router,
        process_registry,
        strategy,
    )
    .await;
}

fn register_window_commands(router: &Arc<FerrumIpcRouter>) {
    let r_create = Arc::clone(router);
    router.register_command(
        "window:create".to_string(),
        move |args: serde_json::Value| {
            let config: ferrum_ipc_protocol::messages::WindowConfig = serde_json::from_value(
                args.clone(),
            )
            .map_err(|e| serde_json::json!({ "err": format!("bad window config: {}", e) }))?;
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let payload = ferrum_ipc_protocol::messages::WindowCreatePayload { config, url };
            let payload_bytes = serde_json::to_vec(&payload)
                .map_err(|e| serde_json::json!({ "err": format!("Serialization error: {}", e) }))?;
            let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                ferrum_ipc_protocol::messages::MessageType::WindowCreate,
                0,
                0,
                0,
                payload_bytes.len() as u32,
            );

            let r2 = Arc::clone(&r_create);
            tokio::spawn(async move {
                let _ = r2
                    .dispatch_packet(crate::ipc::ProcessIdentity::App, &header, &payload_bytes)
                    .await;
            });

            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

/// Register the `splashscreen:close` invoke command (P-16).
///
/// JS apps with a splash window call
/// `window.ferrum.splashscreen.close()` (or `.close('custom-label')`)
/// once the main window's first frame has fired. The handler builds
/// a `WindowCommand` with `command = "destroy"` and dispatches it to
/// the App process's window registry, where it tears down the native
/// window and frees the WebRender memory immediately. The optional
/// `label` arg defaults to `"splash"` (the canonical label documented
/// in `docs/splash_screen_integration.md`).
fn register_splashscreen_commands(router: &Arc<FerrumIpcRouter>) {
    let r_close = Arc::clone(router);
    router.register_command(
        "splashscreen:close".to_string(),
        move |args: serde_json::Value| {
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("splash")
                .to_string();
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: label,
                command: "destroy".to_string(),
                args: serde_json::json!({}),
            };
            let payload_bytes = serde_json::to_vec(&payload)
                .map_err(|e| serde_json::json!({ "err": format!("Serialization error: {}", e) }))?;
            let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                ferrum_ipc_protocol::messages::MessageType::WindowCommand,
                0,
                0,
                0,
                payload_bytes.len() as u32,
            );

            let r2 = Arc::clone(&r_close);
            tokio::spawn(async move {
                let _ = r2
                    .dispatch_packet(crate::ipc::ProcessIdentity::App, &header, &payload_bytes)
                    .await;
            });

            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

/// Register the `app:mark-boot-good` invoke command (P-20).
///
/// JS apps call `window.ferrum.invoke('app:mark-boot-good')` once
/// their first frame has rendered stably to tell the rollback
/// registry "this build is healthy, don't auto-revert me". Idempotent
/// — calling it twice is safe and only updates the registry file
/// once. The Rust-side equivalent is `FerrumEngineCore::mark_boot_good`,
/// which the App process calls from its `DelegateAction::RevealWindow`
/// path as a fallback.
fn register_app_lifecycle_commands(
    router: &Arc<FerrumIpcRouter>,
    rollback_slot: Arc<parking_lot::Mutex<Option<Arc<ferrum_updater::RollbackRegistry>>>>,
) {
    router.register_command(
        "app:mark-boot-good".to_string(),
        move |_args: serde_json::Value| {
            if let Some(reg) = rollback_slot.lock().clone() {
                reg.mark_good();
                Ok(serde_json::json!({ "ok": true, "marked": true }))
            } else {
                Ok(serde_json::json!({
                    "ok": false,
                    "err": "rollback registry not installed (no updater config)"
                }))
            }
        },
    );
}

/// Register the bridge invoke commands for the system tray (P-06).
///
/// This is a thin layer over `MessageType::WindowCommand` so JS can
/// opt into the tray at runtime without touching the
/// `keep_alive_on_window_all_closed` config flag. The actual
/// `TrayIcon` lives in the App process — we just forward a
/// `WindowCommand` with `window_label = "*"` so the App's dispatch
/// can route it to the global tray handler (instead of any specific
/// window).
fn register_tray_bridge_commands(router: &Arc<FerrumIpcRouter>) {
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
            let rgba = args
                .get("rgba")
                .and_then(|v| v.as_str())
                .ok_or_else(|| serde_json::json!({ "err": "missing string 'rgba'" }))?
                .to_string();
            let size = args.get("size").and_then(|v| v.as_u64()).unwrap_or(32);
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "tray:set-icon".to_string(),
                args: serde_json::json!({ "rgba": rgba, "size": size }),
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

fn register_menu_bridge_commands(router: &Arc<FerrumIpcRouter>) {
    let r_set = Arc::clone(router);
    router.register_command("menu:set".to_string(), move |args: serde_json::Value| {
        let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
            window_label: "*".to_string(),
            command: "menu:set".to_string(),
            args,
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
        let r_clone = Arc::clone(&r_set);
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
            .map_err(|_| serde_json::json!({ "err": "menu:set thread died" }))?
            .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
        Ok(serde_json::json!({ "ok": true }))
    });
}

fn register_shortcut_bridge_commands(
    router: &Arc<FerrumIpcRouter>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
) {
    let r_set = Arc::clone(router);
    let e = Arc::clone(enforcer);
    router.register_command(
        "shortcut:registerGlobal".to_string(),
        move |args: serde_json::Value| {
            if !e.verify_generic_permission("shortcut:global") {
                return Err(serde_json::json!({ "err": "Permission denied: shortcut:global" }));
            }
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "shortcut:register-global".to_string(),
                args,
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
            let r_clone = Arc::clone(&r_set);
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
                .map_err(|_| serde_json::json!({ "err": "register-global thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );

    let r_unset = Arc::clone(router);
    router.register_command(
        "shortcut:unregisterGlobal".to_string(),
        move |args: serde_json::Value| {
            let payload = ferrum_ipc_protocol::messages::WindowCommandPayload {
                window_label: "*".to_string(),
                command: "shortcut:unregister-global".to_string(),
                args,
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
            let r_clone = Arc::clone(&r_unset);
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
                .map_err(|_| serde_json::json!({ "err": "unregister-global thread died" }))?
                .map_err(|e| serde_json::json!({ "err": format!("{e:?}") }))?;
            Ok(serde_json::json!({ "ok": true }))
        },
    );
}

fn register_http_commands(
    router: &Arc<FerrumIpcRouter>,
    enforcer: &Arc<crate::host::enforcer::CentralizedCapabilityEnforcer>,
    proxy_registry: &Arc<ferrum_net::ProxyRegistry>,
) {
    #[derive(serde::Deserialize)]
    struct HttpFetchArgs {
        url: String,
        method: Option<String>,
        headers: Option<std::collections::HashMap<String, String>>,
        body: Option<String>,
        timeout_ms: Option<u64>,
    }

    let enforcer = Arc::clone(enforcer);
    let proxy_registry = Arc::clone(proxy_registry);

    router.register_command("http:fetch".to_string(), move |args: serde_json::Value| {
        let fetch_args: HttpFetchArgs = serde_json::from_value(args)
            .map_err(|e| serde_json::json!({ "err": format!("bad payload: {e}") }))?;

        // P-28: SSRF guard runs *before* the enforcer. The
        // user-supplied `network:fetch` rule cannot override the
        // hard block on private/loopback hosts. We surface the
        // precise rejection reason so the shim can log it; the
        // guard's structured error is the only place these strings
        // are produced so they are stable for CI assertions.
        if let Err(rejection) = ssrf_guard::ssrf_check(&fetch_args.url) {
            return Err(serde_json::json!({
                "err": format!("SSRF guard rejected http:fetch: {rejection}")
            }));
        }

        let method_raw = fetch_args.method.as_deref().unwrap_or("GET");
        let method_upper = method_raw.trim().to_uppercase();

        if !enforcer.verify_network_permission("network:fetch", &fetch_args.url, &method_upper) {
            return Err(serde_json::Value::String(
                "Permission denied: network:fetch".to_string(),
            ));
        }

        let parsed_url = url::Url::parse(&fetch_args.url)
            .map_err(|e| serde_json::Value::String(format!("invalid URL: {e}")))?;

        let method = reqwest::Method::from_bytes(method_upper.as_bytes())
            .map_err(|e| serde_json::Value::String(format!("invalid HTTP method: {e}")))?;

        let proxy_client = proxy_registry
            .client(None)
            .map_err(|e| serde_json::Value::String(format!("proxy error: {e}")))?;

        let mut req_builder = proxy_client
            .request(method, parsed_url)
            .map_err(|e| serde_json::Value::String(format!("request build error: {e}")))?;

        if let Some(headers) = fetch_args.headers {
            for (k, v) in headers {
                if let (Ok(header_name), Ok(header_val)) = (
                    reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                    reqwest::header::HeaderValue::from_str(&v),
                ) {
                    req_builder = req_builder.header(header_name, header_val);
                }
            }
        }

        if let Some(body) = fetch_args.body {
            req_builder = req_builder.body(body);
        }

        let timeout_ms = fetch_args.timeout_ms.unwrap_or(30000);
        req_builder = req_builder.timeout(std::time::Duration::from_millis(timeout_ms));

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(format!("failed to build runtime: {e}")));
                    return;
                }
            };
            let res = rt.block_on(async {
                let response = req_builder
                    .send()
                    .await
                    .map_err(|e| format!("HTTP request failed: {e}"))?;
                let status = response.status().as_u16();

                let mut resp_headers = std::collections::HashMap::new();
                for (k, v) in response.headers() {
                    if let Ok(val_str) = v.to_str() {
                        resp_headers.insert(k.as_str().to_string(), val_str.to_string());
                    }
                }

                const MAX_BODY_BYTES: usize = 10 * 1024 * 1024; // 10 MiB
                let bytes = response
                    .bytes()
                    .await
                    .map_err(|e| format!("failed to read response body: {e}"))?;
                if bytes.len() > MAX_BODY_BYTES {
                    return Err("response body exceeds maximum allowed size (10 MiB)".to_string());
                }

                let body_text = String::from_utf8_lossy(&bytes).to_string();
                use base64::Engine;
                let body_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);

                Ok((status, resp_headers, body_text, body_b64))
            });
            let _ = tx.send(res);
        });

        let (status, resp_headers, body_text, body_b64) = rx
            .recv()
            .map_err(|_| serde_json::Value::String("request thread panicked".to_string()))?
            .map_err(serde_json::Value::String)?;

        let is_ok = status >= 200 && status < 300;
        Ok(serde_json::json!({
            "status": status,
            "ok": is_ok,
            "headers": resp_headers,
            "body": body_text,
            "body_text": body_text,
            "body_b64": body_b64
        }))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::config::{FerrumConfig, PermissionRule, PermissionScope};

    #[test]
    fn bundle_font_urls_are_confined_and_encoded() {
        let root = std::env::temp_dir().join(format!(
            "ferrum-font-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(root.join("fonts/brand family")).unwrap();
        std::fs::write(root.join("fonts/brand family/Regular.woff2"), b"font").unwrap();

        let url =
            resolve_bundle_font_url_from("fonts/brand family/Regular.woff2", &root, "ferrum://app")
                .unwrap();
        assert_eq!(url, "ferrum://app/fonts/brand%20family/Regular%2Ewoff2");
        assert!(resolve_bundle_font_url_from("../secret.ttf", &root, "ferrum://app").is_err());
        assert!(resolve_bundle_font_url_from("fonts/icon.svg", &root, "ferrum://app").is_err());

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

    // P-28: SSRF guard integration tests. The guard runs *before*
    // the enforcer, so even granting a wildcard `network:fetch` rule
    // must NOT allow private/loopback hosts. Each test below
    // grants a wide allowlist and then sends an adversarial URL;
    // the expected outcome is a structured rejection from the
    // guard, not a connect attempt.

    #[tokio::test]
    async fn test_p28_ssrf_blocks_aws_metadata_ip() {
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
    async fn test_p28_ssrf_blocks_localhost() {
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
    async fn test_p28_ssrf_blocks_rfc1918_private_ip() {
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
    async fn test_p28_ssrf_blocks_file_scheme() {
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
    async fn test_p28_ssrf_blocks_ftp_scheme() {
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

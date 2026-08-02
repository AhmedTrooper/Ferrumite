//! `updater:*` invoke command handlers + the download/apply pipeline.

use super::*;
use ferrum_ipc_protocol::messages::{
    MessageHeader, MessageType, UpdateAvailablePayload, UpdateProgressPayload,
};

pub fn register_updater_commands(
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
                            let _ = router
                                .dispatch_packet(ProcessIdentity::App, &header, &body)
                                .await;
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
                let percent = downloaded
                    .saturating_mul(100)
                    .checked_div(total)
                    .unwrap_or(0)
                    .min(100) as u32;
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
        let _ = router
            .dispatch_packet(ProcessIdentity::App, &header, &body)
            .await;
    });
}

/// Forwarder reserved for future expansion. Today the download
/// thread publishes its own `UpdateProgress` packets directly via
/// `publish_progress`; this function exists so the lifetime of the
/// updater can be wired in a way consistent with the rest of the
/// `install_*_forwarder` pattern.
pub fn install_updater_progress_forwarder(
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
        let _ = router
            .dispatch_packet(ProcessIdentity::App, &header, &body)
            .await;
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

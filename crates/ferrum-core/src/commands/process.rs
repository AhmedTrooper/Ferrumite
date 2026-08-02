//! `process:*` invoke command handlers + the registry-to-IPC forwarder.
//!
//! Extracted from `lib.rs` (P-07) so each command surface lives in its
//! own module. Behaviour is unchanged: every function here was moved
//! verbatim. Public re-exports stay at the `lib.rs` level for the few
//! callers outside the crate.

use super::*;

/// Register `process:spawn`, `process:list`, `process:get`,
/// `process:kill`, `process:kill-tree`, and `process:shutdown-all`
/// on the router. JS calls these through the standard
/// `invoke('process:spawn', { ... })` pipeline; the `enforcer` gates
/// every call site so a missing permission rule returns a structured
/// error before we touch the registry (P-27).
pub fn register_process_commands(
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

pub(crate) fn parse_kill_args(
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

pub(crate) fn parse_kill_tree_args(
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
pub fn install_process_event_forwarder(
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
                let _ = router
                    .dispatch_packet(ProcessIdentity::App, &header, &payload)
                    .await;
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
                let _ = router
                    .dispatch_packet(ProcessIdentity::App, &header, &payload)
                    .await;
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

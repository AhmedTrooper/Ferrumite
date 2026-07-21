use crate::ipc::FerrumIpcRouter;
use ferrum_ipc_protocol::codec::{deserialize_header, serialize_header};
use ferrum_ipc_protocol::messages::{
    HandshakeMessage, MessageHeader, MessageType, PluginCommandPayload, PluginKillPayload,
    PluginResponsePayload, PluginSpawnPayload, PluginSpawnedPayload, PluginWorkerExecPayload,
    PluginWorkerResultPayload,
};
use ipc_channel::ipc::{self, IpcOneShotServer, IpcSender};
use std::collections::HashMap;
use std::process::Command;
use std::sync::Mutex;

/// Per-worker book-keeping owned by the broker.
struct WorkerRecord {
    /// `IpcSender<Vec<u8>>` into the worker (used to forward
    /// `PluginCommand` payloads and `PluginWorkerExec` exec messages).
    sender: IpcSender<Vec<u8>>,
    /// OS pid so `PluginKill` can SIGKILL on platforms that need it
    /// (Windows). On Unix we prefer `Child::kill()`.
    pid: u32,
}

/// Called by `ferrum-helper --type=plugin-broker`. Runs in the Plugin
/// Broker child process — it supervises plugin workers (`--type=plugin-worker`)
/// for the lifetime of the application.
///
/// Wire-level responsibilities (P-18):
/// 1. Handshake with Main via the bootstrap link so Main has a sender
///    to push us `PluginSpawn` / `PluginCommand` / `PluginKill` /
///    `Shutdown` packets.
/// 2. On `PluginSpawn`: create a fresh bootstrap token, spawn
///    `ferrum-helper --type=plugin-worker --bootstrap-channel=…`, accept
///    the worker's handshake, register the worker, and reply to Main
///    with `PluginSpawned { plugin_id, pid }`.
/// 3. On `PluginCommand`: route the payload to the matching worker's
///    sender (already wrapped in the broker-specific header, so the
///    worker just sees a `PluginWorkerExec` message).
/// 4. On `PluginKill`: take the worker out of the registry and SIGKILL
///    it. Reply `PluginCrashed` so Main can update its UI.
/// 5. On `Shutdown`: drain the registry, kill all workers, return.
pub fn run_plugin_broker(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[Plugin Broker] Starting isolated Plugin Broker process.");

    // 1. Connect to Main via the bootstrap channel.
    let main_bootstrap_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;

    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;

    main_bootstrap_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;

    let main_sender: IpcSender<Vec<u8>> = reply_rx.recv()?;
    println!("[Plugin Broker] Handshake complete, entering event loop.");

    // 2. Worker registry. The Mutex serialises inserts / removes so the
    //    receive-loop can run on a single thread (which is what the
    //    existing event loop assumes).
    let workers: Mutex<HashMap<String, WorkerRecord>> = Mutex::new(HashMap::new());

    // The helper binary path is `current_exe()` — the broker itself
    // was launched from the same binary, so spawning a sibling is
    // straightforward.
    let helper_binary = std::env::current_exe()
        .map_err(|e| format!("plugin broker: current_exe failed: {e}"))?;

    // 3. Broker event loop.
    while let Ok(packet) = my_receiver.recv() {
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            eprintln!("[Plugin Broker] packet shorter than header ({} bytes)", packet.len());
            continue;
        }
        let Ok(header) = deserialize_header(&packet[..header_size]) else {
            eprintln!("[Plugin Broker] failed to deserialize header");
            continue;
        };
        let payload = &packet[header_size..];

        match header.msg_type {
            MessageType::ChannelGrant => {
                println!("[Plugin Broker] Received ChannelGrant.");
                // ChannelGrant is the Main-side broadcast that tells us
                // about other connected endpoints (renderer, gpu). For
                // the workers we don't need to forward them — workers
                // talk to Main via us.
            }

            MessageType::PluginSpawn => {
                if let Err(e) =
                    handle_plugin_spawn(&helper_binary, &workers, &main_sender, payload, header)
                {
                    eprintln!("[Plugin Broker] PluginSpawn failed: {e}");
                }
            }

            MessageType::PluginCommand => {
                // Legacy / safety-net arm. P-21 producers should send
                // `PluginWorkerExec` directly with a bincode payload
                // (handled by the next arm). Keep this arm for any
                // future producers that still emit the legacy JSON
                // `PluginCommandPayload` envelope.
                if let Ok(cmd) = serde_json::from_slice::<PluginCommandPayload>(payload) {
                    route_to_worker(&workers, &cmd.plugin_id, payload, header.msg_type);
                } else {
                    eprintln!("[Plugin Broker] PluginCommand: bad payload");
                }
            }

            // Forward an exec request to the worker. P-21: the
            // payload is `bincode(PluginWorkerExecPayload)` with a
            // `plugin_id: String` field, so we can look the worker up
            // directly under the exact key the broker registered it
            // against in `handle_plugin_spawn` (no more
            // `worker-{u64}` mismatch). The packet is forwarded
            // verbatim — the worker speaks the same bincode codec, so
            // there is no re-encode hop.
            MessageType::PluginWorkerExec => {
                match bincode::deserialize::<PluginWorkerExecPayload>(payload) {
                    Ok(exec) => {
                        // Look up by string plugin_id directly. We
                        // deliberately do NOT consult `header.plugin_id`
                        // because that field is a numeric `u64`
                        // (`MessageHeader::plugin_id`) and was the
                        // source of the pre-P-21 routing mismatch.
                        if let Ok(guard) = workers.lock() {
                            if let Some(rec) = guard.get(&exec.plugin_id) {
                                if let Err(e) = rec.sender.send(packet.clone()) {
                                    eprintln!(
                                        "[Plugin Broker] route to worker '{}': {e}",
                                        exec.plugin_id
                                    );
                                }
                            } else {
                                eprintln!(
                                    "[Plugin Broker] PluginWorkerExec for unknown plugin_id '{}'",
                                    exec.plugin_id
                                );
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "[Plugin Broker] PluginWorkerExec: bad bincode payload: {e}"
                        );
                    }
                }
            }

            // P-21: a worker has finished an exec call. Deserialize
            // the bincode result, repackage as a JSON
            // `PluginResponsePayload` (the Main side parses with
            // serde_json to keep the outer-mesh codec consistent),
            // and ship it up to Main.
            MessageType::PluginWorkerResult => {
                match bincode::deserialize::<PluginWorkerResultPayload>(payload) {
                    Ok(result) => {
                        let response = PluginResponsePayload {
                            plugin_id: result.plugin_id.clone(),
                            request_id: result.request_id,
                            payload: result.payload.clone(),
                        };
                        let response_bytes = match serde_json::to_vec(&response) {
                            Ok(b) => b,
                            Err(e) => {
                                eprintln!(
                                    "[Plugin Broker] serialise PluginResponse: {e}"
                                );
                                continue;
                            }
                        };
                        let response_header = MessageHeader::new(
                            MessageType::PluginResponse,
                            header.sequence_id,
                            header.plugin_id,
                            0,
                            response_bytes.len() as u32,
                        );
                        let mut framed = serialize_header(&response_header).to_vec();
                        framed.extend_from_slice(&response_bytes);
                        let _ = main_sender.send(framed);
                    }
                    Err(e) => {
                        eprintln!(
                            "[Plugin Broker] PluginWorkerResult: bad bincode payload: {e}"
                        );
                    }
                }
            }

            MessageType::PluginKill => {
                if let Ok(kill) = serde_json::from_slice::<PluginKillPayload>(payload) {
                    let mut guard = workers.lock().expect("workers mutex poisoned");
                    if let Some(rec) = guard.remove(&kill.plugin_id) {
                        println!(
                            "[Plugin Broker] Killing plugin worker '{}' (pid={})",
                            kill.plugin_id, rec.pid
                        );
                        // Best-effort kill via OS signal. We don't keep
                        // the `Child` handle around (the helper sandbox
                        // is fine without it on Linux; on Windows the
                        // pid is enough for `taskkill /F`).
                        #[cfg(unix)]
                        unsafe {
                            libc::kill(rec.pid as i32, libc::SIGKILL);
                        }
                        #[cfg(windows)]
                        {
                            let _ = Command::new("taskkill")
                                .args(["/F", "/PID", &rec.pid.to_string()])
                                .output();
                        }
                        let reply = PluginSpawnedPayload {
                            plugin_id: kill.plugin_id.clone(),
                            pid: 0, // signals "stopped" to Main.
                        };
                        let reply_bytes = match serde_json::to_vec(&reply) {
                            Ok(b) => b,
                            Err(_) => continue,
                        };
                        let reply_header = MessageHeader::new(
                            MessageType::PluginCrashed,
                            header.sequence_id,
                            header.plugin_id,
                            0,
                            reply_bytes.len() as u32,
                        );
                        let mut framed = serialize_header(&reply_header).to_vec();
                        framed.extend_from_slice(&reply_bytes);
                        let _ = main_sender.send(framed);
                    }
                }
            }

            MessageType::Shutdown => {
                println!("[Plugin Broker] Shutting down all workers and exiting.");
                let mut guard = workers.lock().expect("workers mutex poisoned");
                for (id, rec) in guard.drain() {
                    println!("[Plugin Broker] terminating worker '{}' (pid={})", id, rec.pid);
                    #[cfg(unix)]
                    unsafe {
                        libc::kill(rec.pid as i32, libc::SIGKILL);
                    }
                    #[cfg(windows)]
                    {
                        let _ = Command::new("taskkill")
                            .args(["/F", "/PID", &rec.pid.to_string()])
                            .output();
                    }
                }
                break;
            }

            _ => {
                eprintln!(
                    "[Plugin Broker] unhandled message type {:?}",
                    header.msg_type
                );
            }
        }
    }

    Ok(())
}

/// Spawn a single plugin worker and register it.
fn handle_plugin_spawn(
    helper_binary: &std::path::Path,
    workers: &Mutex<HashMap<String, WorkerRecord>>,
    main_sender: &IpcSender<Vec<u8>>,
    payload: &[u8],
    header: MessageHeader,
) -> Result<(), String> {
    let spawn: PluginSpawnPayload = serde_json::from_slice(payload)
        .map_err(|e| format!("PluginSpawn payload: {e}"))?;

    println!(
        "[Plugin Broker] Spawning PluginWorker plugin_id={} wasm_path={}",
        spawn.plugin_id, spawn.wasm_path
    );

    // 1. Bootstrap link for the worker.
    let (bootstrap_name, server): (
        String,
        IpcOneShotServer<HandshakeMessage>,
    ) = FerrumIpcRouter::create_bootstrap_link().map_err(|e| format!("bootstrap link: {e:?}"))?;

    // 2. Spawn the worker.
    let mut child = Command::new(helper_binary)
        .arg("--type=plugin-worker")
        .arg(format!("--bootstrap-channel={}", bootstrap_name))
        .arg(format!("--plugin-id={}", spawn.plugin_id))
        .arg(format!("--wasm-path={}", spawn.wasm_path))
        .arg(format!("--token={}", spawn.token))
        .spawn()
        .map_err(|e| format!("spawn helper: {e}"))?;

    let pid = child.id();

    // 3. Wait for the worker to handshake.
    let handshake = match server.accept() {
        Ok((_ctx, h)) => h,
        Err(e) => {
            let _ = child.kill();
            return Err(format!("accept handshake: {e}"));
        }
    };

    // The worker hands us:
    //   * `handshake.sender`         → its own sender (we send our
    //                                  sender back via this one)
    //   * `handshake.reply_sender`   → an `IpcSender<IpcSender<Vec<u8>>>`
    //                                  that we send our sender on, which
    //                                  the worker then uses to receive
    //                                  messages from us.
    let (us_to_worker_tx, us_to_worker_rx) = ipc::channel::<Vec<u8>>()
        .map_err(|e| format!("create our end of broker↔worker channel: {e}"))?;

    // Send our sender back to the worker via the worker's reply_sender.
    handshake
        .reply_sender
        .send(us_to_worker_tx)
        .map_err(|e| {
            let _ = child.kill();
            format!("send sender to worker: {e}")
        })?;

    // The `sender` field is the worker's sender TO us — use it for
    // sending packets to the worker (in `route_to_worker`).
    let worker_sender = handshake.sender;

    // 4. Register.
    {
        let mut guard = workers.lock().expect("workers mutex poisoned");
        guard.insert(
            spawn.plugin_id.clone(),
            WorkerRecord {
                sender: worker_sender.clone(),
                pid,
            },
        );
    }

    // 5. Spawn a background thread that reads the worker's
    //    `us_to_worker_rx` and forwards worker-originated packets up
    //    to Main. Workers don't talk to Main directly; everything flows
    //    through the broker so the broker stays the supervisor.
    std::thread::spawn({
        let main_sender = main_sender.clone();
        move || {
            while let Ok(packet) = us_to_worker_rx.recv() {
                if main_sender.send(packet).is_err() {
                    // Main went away — exit the forwarding thread.
                    break;
                }
            }
        }
    });

    // 6. Reply to Main with `PluginSpawned { plugin_id, pid }`.
    let reply = PluginSpawnedPayload {
        plugin_id: spawn.plugin_id,
        pid,
    };
    let reply_bytes = serde_json::to_vec(&reply).map_err(|e| format!("serialise reply: {e}"))?;
    let reply_header = MessageHeader::new(
        MessageType::PluginSpawned,
        header.sequence_id,
        header.plugin_id,
        0,
        reply_bytes.len() as u32,
    );
    let mut framed = serialize_header(&reply_header).to_vec();
    framed.extend_from_slice(&reply_bytes);
    main_sender
        .send(framed)
        .map_err(|e| format!("send PluginSpawned to Main: {e}"))?;

    // 7. Reap the child's exit status in a background thread (no
    //    blocking wait on the broker thread).
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    let _ = PluginWorkerResultPayload {
        plugin_id: String::new(),
        request_id: 0,
        success: true,
        payload: Vec::new(),
    };
    Ok(())
}

/// Route a packet to the matching worker.
fn route_to_worker(
    workers: &Mutex<HashMap<String, WorkerRecord>>,
    plugin_id: &str,
    payload: &[u8],
    msg_type: MessageType,
) {
    let guard = workers.lock().expect("workers mutex poisoned");
    match guard.get(plugin_id) {
        Some(rec) => {
            let header = MessageHeader::new(msg_type, 0, 0, 0, payload.len() as u32);
            let mut framed = serialize_header(&header).to_vec();
            framed.extend_from_slice(payload);
            if let Err(e) = rec.sender.send(framed) {
                eprintln!("[Plugin Broker] route to '{}': {e}", plugin_id);
            }
        }
        None => {
            eprintln!(
                "[Plugin Broker] PluginCommand for unknown plugin_id '{}'",
                plugin_id
            );
        }
    }
}

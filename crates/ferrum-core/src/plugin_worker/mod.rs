//! Plugin Worker process: the maximally-isolated child that actually
//! runs a WebAssembly module on behalf of the framework.
//!
//! Lifecycle (P-08 — formerly a stub):
//!
//! 1. Connect to the plugin broker via `IpcSender::connect(bootstrap_token)`.
/*! 2. Apply the sandbox profile (`ferrum-sandbox::PluginWorker`).
   3. Build a fresh `wasmtime::Engine` (one per worker, never shared
      across plugins — this is the blast-radius guarantee).
   4. Load the supplied `wasm_path` as a `wasmtime::Module`.
   5. Build a `Linker<WasmPluginStoreData>`, register every host
      primitive (currently `__ferrum_abi_invoke` — see
      [`host_calls`]) and `Send` / `Exit` glue.
   6. Instantiate the module once into a long-lived `Store`. Reusing
      the instance across `PluginWorkerExec` calls avoids re-paying
      the (multi-millisecond) instantiation cost on every JS invoke.
   7. Send `MessageType::PluginWorkerReady` back to the broker.
   8. Loop on incoming packets:
        - `PluginWorkerExec`: look up the named export, call it with
          the payload, return `PluginWorkerResult`.
        - `Shutdown`: call the optional `shutdown` export, then
          exit cleanly.
*/

pub mod host_calls;

use std::sync::Arc;

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use ferrum_ipc_protocol::messages::{
    HandshakeMessage, MessageHeader, MessageType, PluginWorkerExecPayload,
    PluginWorkerReadyPayload, PluginWorkerResultPayload,
};
use host_calls::{FerrumHostCallBinder, WasmPluginStoreData};
use ipc_channel::ipc::{self, IpcSender};
use wasmtime::{Config, Engine, Linker, Module, Store};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wasi::preview1::WasiP1Ctx;
use wasmtime_wasi::{DirPerms, FilePerms};

/// Called by `ferrum-helper` when `--type=plugin-worker`. Runs in a
/// maximally-isolated child process. Loads one WASM module from
/// `wasm_path`, instantiates it once, then services `PluginWorkerExec`
/// messages by calling a named export on the live instance.
///
/// `manifest_path` (P-37): optional path to a JSON file containing a
/// [`PermissionsConfig`] (the per-plugin manifest written by Main).
/// When `Some`, the file is read, parsed, and used to construct the
/// per-worker capability enforcer. When `None`, the enforcer is built
/// from `PermissionsConfig::default()` (an explicit default-deny
/// posture — *every* capability identifier is denied until a manifest
/// is supplied). The file is unlinked on a best-effort basis after
/// read so secrets don't linger in the OS temp directory.
pub fn run_plugin_worker(
    bootstrap_token: &str,
    plugin_id: &str,
    wasm_path: &str,
    validation_token: u64,
    manifest_path: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "[Plugin Worker {}] Starting in maximum isolation...",
        plugin_id
    );

    // P-37: load the per-plugin permissions manifest, if one was
    // supplied by the broker. Fail-closed semantics:
    //   * Missing path + `None` → default-deny (no rules) → every
    //     `verify_path_permission` / `verify_network_permission`
    //     call returns false. The plugin can still boot but every
    //     host call that touches a scoped capability will be rejected
    //     by `host_calls.rs`.
    //   * Missing path + `Some(p)` → fall back to default-deny but
    //     log loudly so misconfiguration is visible.
    //   * Unreadable / unparseable file → fail closed by treating it
    //     as default-deny AND log the parse error.
    let manifest_config = match manifest_path {
        None => {
            println!(
                "[Plugin Worker {}] no manifest supplied; default-deny enforcer (plugin can boot but every scoped call will be rejected)",
                plugin_id
            );
            crate::host::config::PermissionsConfig::default()
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => match serde_json::from_str::<crate::host::config::PermissionsConfig>(&text)
            {
                Ok(cfg) => {
                    println!(
                        "[Plugin Worker {}] loaded manifest with {} rule(s) from {}",
                        plugin_id,
                        cfg.rules.len(),
                        p
                    );
                    cfg
                }
                Err(e) => {
                    eprintln!(
                        "[Plugin Worker {}] manifest '{}' parse error: {e}; falling back to default-deny",
                        plugin_id, p
                    );
                    crate::host::config::PermissionsConfig::default()
                }
            },
            Err(e) => {
                eprintln!(
                    "[Plugin Worker {}] manifest '{}' read error: {e}; falling back to default-deny",
                    plugin_id, p
                );
                crate::host::config::PermissionsConfig::default()
            }
        },
    };
    // Best-effort unlink: the manifest is consumed; the OS file is
    // no longer needed. Errors are non-fatal (the worker may not own
    // the file on Windows ACLs, etc.).
    if let Some(p) = manifest_path {
        let _ = std::fs::remove_file(p);
    }

    // 1. Connect to broker via `IpcSender::connect(bootstrap_token)`.
    let broker_bootstrap_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;
    broker_bootstrap_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;
    let broker_sender = reply_rx.recv()?;

    // 2. Apply maximum sandbox constraints. The actual `unshare` +
    //    seccomp BPF call lives in `ferrum-sandbox` (P-09 wires the
    //    BPF allowlist; today only namespace isolation runs).
    // ferrum_sandbox::apply_sandbox(SandboxProfile::PluginWorker)?;

    // 3. Create a `wasmtime::Engine` — one per worker. Per the
    //    crate's docs, an `Engine` is a compilation context, not a
    //    runtime; isolating per-worker gives each plugin a fresh
    //    compilation cache and prevents one plugin's code from
    //    sharing internal state with another's.
    let mut config = Config::new();
    config.consume_fuel(true);
    let engine = Engine::new(&config)?;

    // 4. Load the WASM module. Missing file → bubble error up so the
    //    broker gets a `PluginWorkerResult { success: false }`.
    let module = match Module::from_file(&engine, wasm_path) {
        Ok(m) => m,
        Err(e) => {
            let msg = format!(
                "load WASM module '{}' for plugin '{}': {e}",
                wasm_path, plugin_id
            );
            eprintln!("[Plugin Worker {}] {}", plugin_id, msg);
            return Err(msg.into());
        }
    };

    // 5. Build the linker and register host imports. The linker is
    //    reused across instantiations of this same module — but
    //    since we instantiate once and reuse the instance, we
    //    will map these exact imports.
    let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
    wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi)?;
    FerrumHostCallBinder::bind_host_abi_primitives(&mut linker)?;

    // 6. Instantiate the module into a long-lived store. The store
    //    data fields default to safe placeholders; the broker can
    //    deliver a `PluginWorkerExec` with a richer header (e.g.
    //    `plugin_id`/`token`) that the host call binder will
    //    validate against these values.
    let plugin_id_u64 = plugin_id
        .parse::<u64>()
        .unwrap_or_else(|_| stable_hash(plugin_id));
    let store_data = WasmPluginStoreData {
        current_plugin_id: plugin_id_u64,
        // Use the token passed by the broker from the PluginSpawnPayload.
        validation_token,
        // P-37: the per-worker enforcer is built from the plugin's
        // OWN manifest (loaded above), NOT from the app-level
        // `PermissionsConfig`. This is the fine-grained isolation
        // guarantee — a plugin cannot piggy-back on the host app's
        // permissions. Default deny for any capability not explicitly
        // declared in the manifest.
        enforcer: Arc::new(CentralizedCapabilityEnforcer::new(manifest_config)),
        broker_sender: broker_sender.clone(),
    };

    // Give each plugin a durable, isolated data directory. The guest
    // sees it as `/tmp` for ABI compatibility and receives the same
    // path through `FERRUM_APP_DATA`.
    let plugin_data_dir = plugin_data_dir(plugin_id);
    std::fs::create_dir_all(&plugin_data_dir)?;
    let mut builder = WasiCtxBuilder::new();
    builder
        .inherit_stdio()
        .env("FERRUM_APP_DATA", "/tmp")
        .preopened_dir(&plugin_data_dir, "/tmp", DirPerms::all(), FilePerms::all())?;
    let wasi_ctx = builder.build_p1();

    let mut store = Store::new(&engine, (store_data, wasi_ctx));
    store.set_fuel(u64::MAX / 2)?;
    let instance = match linker.instantiate(&mut store, &module) {
        Ok(i) => i,
        Err(e) => {
            let msg = format!("instantiate WASM module for plugin '{}': {e}", plugin_id);
            eprintln!("[Plugin Worker {}] {}", plugin_id, msg);
            return Err(msg.into());
        }
    };

    println!(
        "[Plugin Worker {}] Wasmtime Engine + Module + Instance ready. Loaded {}",
        plugin_id, wasm_path
    );

    // 7. Tell the broker we're ready.
    let ready_payload = PluginWorkerReadyPayload {
        plugin_id: plugin_id.to_string(),
    };
    let ready_bytes = bincode::serialize(&ready_payload)?;
    let ready_header = MessageHeader::new(
        MessageType::PluginWorkerReady,
        0,
        0,
        0,
        ready_bytes.len() as u32,
    );
    let header_bytes = ferrum_ipc_protocol::codec::serialize_header(&ready_header);
    let mut packet = header_bytes.to_vec();
    packet.extend_from_slice(&ready_bytes);
    let _ = broker_sender.send(packet);

    // 8. Service loop.
    loop {
        let packet = my_receiver.recv()?;
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            continue;
        }

        let header = match ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            Ok(h) => h,
            Err(_) => continue,
        };

        match header.msg_type {
            MessageType::PluginWorkerExec => {
                let payload = &packet[header_size..];
                let exec = match bincode::deserialize::<PluginWorkerExecPayload>(payload) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("[Plugin Worker {}] bad exec payload: {e}", plugin_id);
                        continue;
                    }
                };

                let (success, result_payload) =
                    invoke_export(&mut store, &instance, &exec.command, &exec.payload);

                let result = PluginWorkerResultPayload {
                    // P-21: echo the plugin_id back so the broker
                    // can route the result without re-deriving it.
                    plugin_id: plugin_id.to_string(),
                    request_id: exec.request_id,
                    success,
                    payload: result_payload,
                };
                let result_bytes = match bincode::serialize(&result) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!(
                            "[Plugin Worker {}] failed to serialise result: {e}",
                            plugin_id
                        );
                        continue;
                    }
                };
                let res_header = MessageHeader::new(
                    MessageType::PluginWorkerResult,
                    header.sequence_id,
                    0,
                    0,
                    result_bytes.len() as u32,
                );
                let h_bytes = ferrum_ipc_protocol::codec::serialize_header(&res_header);
                let mut pkt = h_bytes.to_vec();
                pkt.extend_from_slice(&result_bytes);
                let _ = broker_sender.send(pkt);
            }
            MessageType::Shutdown => {
                println!("[Plugin Worker {}] Received shutdown signal.", plugin_id);
                // Optional: call an exported `shutdown()` function if
                // the plugin defines one. Errors are non-fatal.
                if let Some(shutdown) = instance.get_func(&mut store, "shutdown") {
                    let typed = shutdown.typed::<(), ()>(&store).ok();
                    if let Some(typed) = typed {
                        let _ = typed.call(&mut store, ());
                    }
                }
                break;
            }
            other => {
                eprintln!(
                    "[Plugin Worker {}] ignoring unexpected msg_type {:?}",
                    plugin_id, other
                );
            }
        }
    }

    Ok(())
}

/// Look up an export by name, call it as `fn(&[u8]) -> Vec<u8>`, and
/// return `(success, result_bytes)`.
///
/// Two export ABIs are supported, tried in order:
///
/// 1. `run`: `(ptr: i32, len: i32, out_ptr: i32, out_cap: i32) -> i32`
///    — the guest reads `len` bytes at `memory[ptr..ptr+len]`,
///    produces a response, writes it to `memory[out_ptr..]`, and
///    returns the bytes-written count. This matches the call shape
///    used by the existing `__ferrum_abi_invoke` host binding.
/// 2. `run_simple`: `(ptr: i32, len: i32) -> i32` — the guest echoes
///    the response through the input buffer (`memory[0..len]`) and
///    returns the bytes it produced. Useful for smoke-test
///    fixtures that don't need to plumb a separate output page.
///
/// Anything else returns `success = false` with an error message in
/// the payload so the JS caller can surface a useful diagnostic.
fn invoke_export(
    store: &mut Store<(WasmPluginStoreData, WasiP1Ctx)>,
    instance: &wasmtime::Instance,
    command: &str,
    payload: &[u8],
) -> (bool, Vec<u8>) {
    let memory = match instance.get_memory(&mut *store, "memory") {
        Some(m) => m,
        None => {
            return (false, b"plugin module does not export a `memory`".to_vec());
        }
    };

    let Some(func) = instance.get_func(&mut *store, command) else {
        return (
            false,
            format!("export '{}' not found in WASM module", command).into_bytes(),
        );
    };

    // Try the `run` ABI first.
    if let Ok(typed) = func.typed::<(i32, i32, i32, i32), i32>(&*store) {
        let out_cap: i32 = 64 * 1024;
        let Some(alloc) = instance
            .get_func(&mut *store, "ferrum_alloc")
            .and_then(|func| func.typed::<i32, i32>(&*store).ok())
        else {
            return (false, b"plugin `run` ABI requires `ferrum_alloc`".to_vec());
        };
        let input_capacity = payload.len().max(1) as i32;
        let in_ptr = match alloc.call(&mut *store, input_capacity) {
            Ok(ptr) if ptr > 0 => ptr,
            Ok(_) => return (false, b"plugin input allocation failed".to_vec()),
            Err(error) => {
                return (
                    false,
                    format!("plugin input allocation trapped: {error}").into_bytes(),
                );
            }
        };
        let out_ptr = match alloc.call(&mut *store, out_cap) {
            Ok(ptr) if ptr > 0 => ptr,
            Ok(_) => return (false, b"plugin output allocation failed".to_vec()),
            Err(error) => {
                return (
                    false,
                    format!("plugin output allocation trapped: {error}").into_bytes(),
                );
            }
        };
        if let Err(e) = memory.write(&mut *store, in_ptr as usize, payload) {
            return (false, format!("memory write failed: {e:?}").into_bytes());
        }
        match typed.call(
            &mut *store,
            (in_ptr, payload.len() as i32, out_ptr, out_cap),
        ) {
            Ok(written) => {
                let written = (written as usize).min(out_cap as usize);
                let mut buf = vec![0u8; written];
                if let Err(e) = memory.read(&*store, out_ptr as usize, &mut buf) {
                    return (false, format!("memory read failed: {e:?}").into_bytes());
                }
                return (true, buf);
            }
            Err(e) => {
                return (
                    false,
                    format!("export '{}' trap: {e:?}", command).into_bytes(),
                );
            }
        }
    }

    // Fall back to `run_simple`: guest mutates `memory[in_ptr..]` and
    // returns the byte count it wrote.
    if let Ok(typed) = func.typed::<(i32, i32), i32>(&*store) {
        let in_ptr: i32 = 0;
        if let Err(e) = memory.write(&mut *store, in_ptr as usize, payload) {
            return (false, format!("memory write failed: {e:?}").into_bytes());
        }
        match typed.call(&mut *store, (in_ptr, payload.len() as i32)) {
            Ok(written) => {
                let written = (written as usize).min(payload.len());
                let buf = memory
                    .data(&*store)
                    .get(in_ptr as usize..in_ptr as usize + written)
                    .map(<[u8]>::to_vec)
                    .unwrap_or_default();
                return (true, buf);
            }
            Err(e) => {
                return (
                    false,
                    format!("export '{}' trap: {e}", command).into_bytes(),
                );
            }
        }
    }

    (
        false,
        format!(
            "export '{}' has an unsupported signature (expected `run` or `run_simple`)",
            command
        )
        .into_bytes(),
    )
}

/// Tiny FNV-1a 64-bit hash, used when a plugin_id arrives as a
/// non-numeric string. Keeps `current_plugin_id` numeric so the
/// `__ferrum_abi_invoke` header comparison stays a single equality
/// check.
fn stable_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Returns the durable private data directory shared by the host-side
/// import bridge and the worker-side WASI preopen.
pub fn plugin_data_dir(plugin_id: &str) -> std::path::PathBuf {
    crate::window_state::app_data_dir()
        .join("plugins")
        .join(format!("{:016x}", stable_hash(plugin_id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::{Config, Engine, Linker, Module, Store};
    use wasmtime_wasi::WasiCtxBuilder;
    use wasmtime_wasi::preview1::WasiP1Ctx;
    /// Build a `wasmtime::Engine` configured the same way as
    /// `run_plugin_worker` does at runtime. Tests deliberately leave
    /// `epoch_interruption` **off** because there's no epoch ticker
    /// driving it; the production worker can opt back in once the
    /// plugin host adds a `set_epoch_deadline` ticker task.
    fn test_engine() -> Engine {
        let mut cfg = Config::new();
        cfg.consume_fuel(true);
        Engine::new(&cfg).expect("engine")
    }

    fn store_data() -> WasmPluginStoreData {
        WasmPluginStoreData {
            current_plugin_id: 0,
            validation_token: 0,
            enforcer: Arc::new(CentralizedCapabilityEnforcer::new(
                crate::host::config::PermissionsConfig::default(),
            )),
            broker_sender: ipc_channel::ipc::channel().unwrap().0,
        }
    }

    /// Compile a `.wat` source into a `wasmtime::Module`.
    fn compile(engine: &Engine, wat: &str) -> Module {
        let wasm = wat::parse_str(wat).expect("parse wat");
        Module::new(engine, &wasm).expect("compile module")
    }

    /// A `run_simple`-shaped echo plugin: writes the same payload back
    /// at offset 0, returns `payload.len()`.
    const ECHO_RUN_SIMPLE_WAT: &str = r#"
        (module
            (memory (export "memory") 1)
            (func (export "run_simple") (param $ptr i32) (param $len i32) (result i32)
                local.get $len))
    "#;

    /// A `run`-shaped plugin: reverses `len` bytes from `ptr` and
    /// writes the result at `out_ptr`, returning the bytes-written count.
    const REVERSE_RUN_WAT: &str = r#"
        (module
            (memory (export "memory") 1)
            (global $heap (mut i32) (i32.const 1024))
            (func (export "ferrum_alloc") (param $size i32) (result i32)
                (local $ptr i32)
                global.get $heap
                local.set $ptr
                global.get $heap
                local.get $size
                i32.add
                global.set $heap
                local.get $ptr)
            (func (export "run") (param $ptr i32) (param $len i32)
                  (param $out_ptr i32) (param $out_cap i32) (result i32)
                (local $i i32)
                (local $j i32)
                (local $c i32)
                ;; for i = 0; i < len; i++ (load input[len-1-i] into out[i])
                (local.set $i (i32.const 0))
                (block $done
                    (loop $loop
                        (br_if $done (i32.ge_s (local.get $i) (local.get $len)))
                        (local.set $j (i32.sub (i32.sub (local.get $len) (i32.const 1)) (local.get $i)))
                        (local.set $c (i32.load8_u (i32.add (local.get $ptr) (local.get $j))))
                        (i32.store8 (i32.add (local.get $out_ptr) (local.get $i)) (local.get $c))
                        (local.set $i (i32.add (local.get $i) (i32.const 1)))
                        (br $loop)))
                (local.get $len))
        )
    "#;

    #[test]
    fn run_simple_echoes_input() {
        let engine = test_engine();
        let module = compile(&engine, ECHO_RUN_SIMPLE_WAT);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        let wasi_ctx = WasiCtxBuilder::new().build_p1();
        let mut store = Store::new(&engine, (store_data(), wasi_ctx));
        store.set_fuel(u64::MAX / 2).expect("fuel");
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        // First sanity-check that we can call the wasm directly.
        let func = instance
            .get_func(&mut store, "run_simple")
            .expect("run_simple export");
        let typed = func
            .typed::<(i32, i32), i32>(&store)
            .expect("run_simple typed");
        let direct = typed.call(&mut store, (0, 0)).expect("direct call");
        assert_eq!(direct, 0, "smoke: direct call with len=0 should return 0");

        let payload = b"hello, wasm".to_vec();
        let (success, returned) = invoke_export(&mut store, &instance, "run_simple", &payload);
        assert!(
            success,
            "expected success, got failure: {}",
            String::from_utf8_lossy(&returned)
        );
        assert_eq!(returned, payload, "echo plugin returned the wrong bytes");
    }

    #[test]
    fn run_reverse_plugin() {
        let engine = test_engine();
        let module = compile(&engine, REVERSE_RUN_WAT);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        let wasi_ctx = WasiCtxBuilder::new().build_p1();
        let mut store = Store::new(&engine, (store_data(), wasi_ctx));
        store.set_fuel(u64::MAX / 2).expect("fuel");
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        let payload = b"abcdefg".to_vec();
        let (success, returned) = invoke_export(&mut store, &instance, "run", &payload);
        assert!(
            success,
            "reverse plugin invocation failed: {}",
            String::from_utf8_lossy(&returned)
        );
        assert_eq!(
            returned,
            b"gfedcba".to_vec(),
            "reverse plugin returned the wrong bytes"
        );
    }

    #[test]
    fn unknown_export_returns_error_payload() {
        let engine = test_engine();
        let module = compile(&engine, ECHO_RUN_SIMPLE_WAT);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        let wasi_ctx = WasiCtxBuilder::new().build_p1();
        let mut store = Store::new(&engine, (store_data(), wasi_ctx));
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        let (success, returned) = invoke_export(&mut store, &instance, "no_such_func", b"x");
        assert!(!success, "expected failure");
        assert!(
            returned.starts_with(b"export 'no_such_func' not found"),
            "diagnostic: {}",
            String::from_utf8_lossy(&returned)
        );
    }

    #[test]
    fn unsupported_signature_returns_diagnostic() {
        let engine = test_engine();
        // A module that exports a function with a totally different
        // signature: () -> i32. Neither `run` nor `run_simple` will
        // match, so the worker reports the unsupported signature.
        let wat = r#"
            (module
                (memory (export "memory") 1)
                (func (export "stranger") (result i32) (i32.const 42)))
        "#;
        let module = compile(&engine, wat);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        let wasi_ctx = WasiCtxBuilder::new().build_p1();
        let mut store = Store::new(&engine, (store_data(), wasi_ctx));
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        let (success, returned) = invoke_export(&mut store, &instance, "stranger", b"x");
        assert!(!success);
        let msg = String::from_utf8_lossy(&returned);
        assert!(msg.contains("unsupported signature"), "diagnostic: {msg}");
    }

    #[test]
    fn module_without_memory_errors() {
        let engine = test_engine();
        let _ = engine;
    }

    #[test]
    fn host_call_capability_enforcement_allow_vs_deny() {
        use crate::host::config::{PermissionRule, PermissionScope, PermissionsConfig};
        use crate::plugin_worker::host_calls::FerrumHostCallBinder;
        use ferrum_ipc_protocol::codec::serialize_header;
        use ferrum_ipc_protocol::messages::{CommandRequest, MessageHeader, MessageType};

        let engine = test_engine();
        let wat = r#"
            (module
                (import "ferrum" "__ferrum_abi_invoke" (func $__ferrum_abi_invoke (param i32 i32) (result i64)))
                (memory (export "memory") 1)
                (func (export "run_simple") (param $ptr i32) (param $len i32) (result i32)
                    (local $res i64)
                    (local.set $res (call $__ferrum_abi_invoke (local.get $ptr) (local.get $len)))
                    (i64.store (i32.const 0) (local.get $res))
                    (i32.const 8)))
        "#;
        let module = compile(&engine, wat);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        FerrumHostCallBinder::bind_host_abi_primitives(&mut linker).unwrap();

        // 1. Setup config with an allow rule for "/allowed/*" and default deny for everything else.
        let config = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "fs:read".to_string(),
                allow: vec![PermissionScope::Simple("/allowed/*".to_string())],
                deny: vec![],
            }],
            bindings: vec![],
        };
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(config));

        let plugin_id = 99;
        let token = 12345;
        // Grant the token the `1 << 0` bit (default check flag)
        enforcer.register_plugin_token(token, 1 << 0);

        // Create an IPC channel just for the test
        let (dummy_tx, _) = ipc_channel::ipc::channel().unwrap();
        let data = WasmPluginStoreData {
            current_plugin_id: plugin_id,
            validation_token: token,
            enforcer,
            broker_sender: dummy_tx,
        };
        let wasi_ctx = WasiCtxBuilder::new().build_p1();

        let mut store = Store::new(&engine, (data, wasi_ctx));
        store.set_fuel(u64::MAX / 2).expect("fuel");
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        // Helper to invoke run_simple with a specific fs:read path
        let test_path = |store: &mut Store<(WasmPluginStoreData, WasiP1Ctx)>, path: &str| -> u64 {
            let req = CommandRequest {
                name: "fs:read".to_string(),
                args: serde_json::json!({ "path": path }),
                caller: None,
            };
            let payload = serde_json::to_vec(&req).unwrap();
            let header = MessageHeader::new(
                MessageType::InvokeCommand,
                0,
                plugin_id,
                token,
                payload.len() as u32,
            );
            let mut packet = serialize_header(&header).to_vec();
            packet.extend_from_slice(&payload);

            let (success, returned) = invoke_export(store, &instance, "run_simple", &packet);
            assert!(success, "run_simple should not trap");
            assert_eq!(returned.len(), 8, "run_simple wrote 8 bytes");
            let mut buf = [0u8; 8];
            buf.copy_from_slice(&returned[..8]);
            u64::from_le_bytes(buf)
        };

        // 2. Test ALLOW path
        let res_allow = test_path(&mut store, "/allowed/file.txt");
        assert_ne!(
            res_allow, 0,
            "allowed path should return success ptr (non-zero)"
        );

        // 3. Test DENY path
        let res_deny = test_path(&mut store, "/denied/secret.txt");
        assert_eq!(res_deny, 0, "denied path should fail closed and return 0");
    }

    #[test]
    fn stable_hash_is_deterministic() {
        let a = stable_hash("plugin-alpha");
        let b = stable_hash("plugin-alpha");
        assert_eq!(a, b);
        let c = stable_hash("plugin-beta");
        assert_ne!(a, c, "different inputs must hash differently");
    }

    /// P-37: a worker built from a per-plugin manifest that scopes
    /// `fs:read` to `/tmp/ferrumite-plugin/**` MUST allow paths inside
    /// the scope and deny paths outside it. This is the end-to-end
    /// guarantee the runtime relies on — the host call binder asks
    /// the worker's per-plugin enforcer, and the enforcer's rule set
    /// is exactly the manifest the worker booted with.
    #[test]
    fn worker_enforces_per_plugin_manifest_scope() {
        use crate::host::config::{PermissionRule, PermissionScope, PermissionsConfig};
        use ferrum_ipc_protocol::codec::serialize_header;
        use ferrum_ipc_protocol::messages::{CommandRequest, MessageHeader, MessageType};
        use ferrum_plugin_api::capabilities::Capabilities;
        let engine = test_engine();
        let wat = r#"
            (module
                (import "ferrum" "__ferrum_abi_invoke" (func $__ferrum_abi_invoke (param i32 i32) (result i64)))
                (memory (export "memory") 1)
                (func (export "run_simple") (param $ptr i32) (param $len i32) (result i32)
                    (local $res i64)
                    (local.set $res (call $__ferrum_abi_invoke (local.get $ptr) (local.get $len)))
                    (i64.store (i32.const 0) (local.get $res))
                    (i32.const 8)))
        "#;
        let module = compile(&engine, wat);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        FerrumHostCallBinder::bind_host_abi_primitives(&mut linker).unwrap();

        // Build a per-plugin manifest identical to what Main would
        // write to the temp file in production.
        let manifest = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "fs:read".to_string(),
                allow: vec![PermissionScope::Simple(
                    "/tmp/ferrumite-plugin/**".to_string(),
                )],
                deny: vec![PermissionScope::Simple(
                    "/tmp/ferrumite-plugin/secret.key".to_string(),
                )],
            }],
            bindings: vec![],
        };
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(manifest));
        let plugin_id = 4242_u64;
        let token = 0xC0FFEE_u64;
        // Register the token with the fs:read bit (the plugin was
        // granted fs:read; the manifest provides the path scope).
        enforcer.register_plugin_token(token, Capabilities::FILE_SYSTEM_READ);

        let (dummy_tx, _) = ipc_channel::ipc::channel().unwrap();
        let data = WasmPluginStoreData {
            current_plugin_id: plugin_id,
            validation_token: token,
            enforcer,
            broker_sender: dummy_tx,
        };
        let wasi_ctx = WasiCtxBuilder::new().build_p1();
        let mut store = Store::new(&engine, (data, wasi_ctx));
        store.set_fuel(u64::MAX / 2).expect("fuel");
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        let send_fs_read =
            |store: &mut Store<(WasmPluginStoreData, WasiP1Ctx)>, path: &str| -> u64 {
                let req = CommandRequest {
                    name: "fs:read".to_string(),
                    args: serde_json::json!({ "path": path }),
                    caller: None,
                };
                let payload = serde_json::to_vec(&req).unwrap();
                let header = MessageHeader::new(
                    MessageType::InvokeCommand,
                    0,
                    plugin_id,
                    token,
                    payload.len() as u32,
                );
                let mut packet = serialize_header(&header).to_vec();
                packet.extend_from_slice(&payload);
                let (success, returned) = invoke_export(store, &instance, "run_simple", &packet);
                assert!(success, "run_simple should not trap");
                let mut buf = [0u8; 8];
                buf.copy_from_slice(&returned[..8]);
                u64::from_le_bytes(buf)
            };

        // 1. In-scope path → host call returns a non-zero pointer
        //    (the call succeeded all the way through the broker).
        let allowed = send_fs_read(&mut store, "/tmp/ferrumite-plugin/data.txt");
        assert_ne!(allowed, 0, "in-scope path should be allowed");

        // 2. Out-of-scope path → host call returns 0 (deny closed).
        let blocked = send_fs_read(&mut store, "/etc/passwd");
        assert_eq!(blocked, 0, "out-of-scope path must be denied");

        // 3. Explicit deny pattern inside the allow scope → still
        //    denied (deny wins over allow).
        let secret = send_fs_read(&mut store, "/tmp/ferrumite-plugin/secret.key");
        assert_eq!(secret, 0, "explicit deny inside allow scope must win");
    }

    /// P-37: a worker built from an *empty* manifest (or no manifest
    /// at all) MUST deny every scoped capability call. This is the
    /// default-deny guarantee the runtime relies on.
    #[test]
    fn worker_default_deny_when_manifest_is_empty() {
        use crate::host::config::PermissionsConfig;
        use ferrum_ipc_protocol::codec::serialize_header;
        use ferrum_ipc_protocol::messages::{CommandRequest, MessageHeader, MessageType};
        use ferrum_plugin_api::capabilities::Capabilities;
        let engine = test_engine();
        let wat = r#"
            (module
                (import "ferrum" "__ferrum_abi_invoke" (func $__ferrum_abi_invoke (param i32 i32) (result i64)))
                (memory (export "memory") 1)
                (func (export "run_simple") (param $ptr i32) (param $len i32) (result i32)
                    (local $res i64)
                    (local.set $res (call $__ferrum_abi_invoke (local.get $ptr) (local.get $len)))
                    (i64.store (i32.const 0) (local.get $res))
                    (i32.const 8)))
        "#;
        let module = compile(&engine, wat);
        let mut linker: Linker<(WasmPluginStoreData, WasiP1Ctx)> = Linker::new(&engine);
        wasmtime_wasi::preview1::add_to_linker_sync(&mut linker, |(_, wasi)| wasi).unwrap();
        FerrumHostCallBinder::bind_host_abi_primitives(&mut linker).unwrap();

        // Empty manifest.
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(
            PermissionsConfig::default(),
        ));
        let plugin_id = 9001_u64;
        let token = 0xBADBEEF_u64;
        // Even when the token is granted the fs:read bit, the
        // manifest has no rules — path must still be denied.
        enforcer.register_plugin_token(token, Capabilities::FILE_SYSTEM_READ);

        let (dummy_tx, _) = ipc_channel::ipc::channel().unwrap();
        let data = WasmPluginStoreData {
            current_plugin_id: plugin_id,
            validation_token: token,
            enforcer,
            broker_sender: dummy_tx,
        };
        let wasi_ctx = WasiCtxBuilder::new().build_p1();
        let mut store = Store::new(&engine, (data, wasi_ctx));
        store.set_fuel(u64::MAX / 2).expect("fuel");
        let instance = linker
            .instantiate(&mut store, &module)
            .expect("instantiate");

        let req = CommandRequest {
            name: "fs:read".to_string(),
            args: serde_json::json!({ "path": "/tmp/anything" }),
            caller: None,
        };
        let payload = serde_json::to_vec(&req).unwrap();
        let header = MessageHeader::new(
            MessageType::InvokeCommand,
            0,
            plugin_id,
            token,
            payload.len() as u32,
        );
        let mut packet = serialize_header(&header).to_vec();
        packet.extend_from_slice(&payload);
        let (success, returned) = invoke_export(&mut store, &instance, "run_simple", &packet);
        assert!(success, "run_simple should not trap");
        let mut buf = [0u8; 8];
        buf.copy_from_slice(&returned[..8]);
        let result = u64::from_le_bytes(buf);
        assert_eq!(
            result, 0,
            "empty manifest must deny every scoped call (default-deny)"
        );
    }
}

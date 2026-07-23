// Inside /crates/ferrum-core/src/plugin_host/host_calls.rs

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use std::sync::Arc;
use wasmtime::{Caller, Linker};
use wasmtime_wasi::preview1::WasiP1Ctx;

/// Data wrapper tracking thread-safe capabilities context state records inside our active Wasm store engine.
#[derive(Clone)]
pub struct WasmPluginStoreData {
    pub current_plugin_id: u64,
    pub validation_token: u64,
    pub enforcer: Arc<CentralizedCapabilityEnforcer>,
    pub broker_sender: ipc_channel::ipc::IpcSender<Vec<u8>>,
}

pub struct FerrumHostCallBinder;

impl FerrumHostCallBinder {
    /// Safe layout registration loop tying raw Wasm runtime calls to our host zero-copy capability enforcer matrix.
    pub fn bind_host_abi_primitives(
        linker: &mut Linker<(WasmPluginStoreData, WasiP1Ctx)>,
    ) -> Result<(), wasmtime::Error> {
        // Expose a fast zero-copy invoke primitive to the Wasm engine: __ferrum_abi_invoke(ptr, len) -> u64
        linker.func_wrap(
            "ferrum",
            "__ferrum_abi_invoke",
            |mut caller: Caller<'_, (WasmPluginStoreData, WasiP1Ctx)>, ptr: u32, len: u32| -> u64 {
                // 1. Instantly verify and extract Wasm memory layer states
                let memory = match caller.get_export("memory") {
                    Some(wasmtime::Extern::Memory(m)) => m,
                    _ => return 0, // Fail closed if memory descriptor mapping is missing
                };

                // 2. Map raw linear memory blocks straight into an unmanaged slice without allocating data heap copies
                // In Wasmtime, passing &caller directly extracts the underlying memory slice context view
                let raw_wasm_memory_slice = memory.data(&caller);

                let start_offset = ptr as usize;
                let end_offset = start_offset + len as usize;

                if end_offset > raw_wasm_memory_slice.len() {
                    return 0; // Guard against out-of-bounds pointer tampering checks
                }

                let packet_bytes = &raw_wasm_memory_slice[start_offset..end_offset];

                // 3. Deserialize packet layout structures instantaneously via our unsafe zero-copy codec bridge
                let header = match ferrum_ipc_protocol::codec::deserialize_header(packet_bytes) {
                    Ok(h) => h,
                    Err(_) => return 0,
                };

                // 4. Force strict identity containment validations to avoid cross-module token hijacking attacks
                let (data, _) = caller.data();
                if header.plugin_id != data.current_plugin_id || header.token != data.validation_token {
                    return 0;
                }

                // 5. Dynamic Capability Verification (Scrutinize command and paths against config rules)
                let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
                if packet_bytes.len() > header_size {
                    let payload = &packet_bytes[header_size..];
                    if let Ok(req) = serde_json::from_slice::<ferrum_ipc_protocol::messages::CommandRequest>(payload) {
                        if req.name.starts_with("fs:") {
                            if let Some(path_val) = req.args.get("path") {
                                if let Some(path_str) = path_val.as_str() {
                                    let is_authorized = data.enforcer.verify_path_permission(&req.name, path_str);
                                    if !is_authorized {
                                        eprintln!("[Enforcer] WASM Plugin Sandbox VIOLATION: Denied access to '{}' for command '{}'", path_str, req.name);
                                        return 0; // Fail closed!
                                    }
                                }
                            }
                        } else if req.name.starts_with("network:") {
                            if let (Some(url_val), Some(method_val)) = (req.args.get("url"), req.args.get("method")) {
                                if let (Some(url_str), Some(method_str)) = (url_val.as_str(), method_val.as_str()) {
                                    let is_authorized = data.enforcer.verify_network_permission(&req.name, url_str, method_str);
                                    if !is_authorized {
                                        eprintln!("[Enforcer] WASM Plugin Sandbox VIOLATION: Denied network fetch [{}]: '{}'", method_str, url_str);
                                        return 0; // Fail closed!
                                    }
                                }
                            }
                        }
                    }
                }

                // 6. Fallback bitmask checks for registered cryptographic credentials
                let required_capability_bit = 1 << 0; // Default lock check flag matrix
                // Sync call — parking_lot::RwLock avoids the nested-runtime panic that the previous
                // tokio::runtime::Handle::current().block_on(...) would trigger from inside a wasmtime
                // host function running on a tokio worker thread (P-12).
                let is_token_authorized = data
                    .enforcer
                    .verify_action_privilege(&header, required_capability_bit);

                if !is_token_authorized {
                    return 0; // Capability violation detected -> Instant silent abort
                }

                // Route the valid packet to the main process broker for actual execution
                let _ = data.broker_sender.send(packet_bytes.to_vec());

                // Pack a mock success pointer token response back to the guest instance registers (upper 32 bits = ptr, lower = len)
                let success_response_ptr = ptr as u64;
                let success_response_len = len as u64;
                (success_response_ptr << 32) | success_response_len
            },
        )?;

        Ok(())
    }
}

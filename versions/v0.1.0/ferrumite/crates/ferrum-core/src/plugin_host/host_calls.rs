// Inside /crates/ferrum-core/src/plugin_host/host_calls.rs

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use std::sync::Arc;
use wasmtime::{Caller, Linker};

/// Data wrapper tracking thread-safe capabilities context state records inside our active Wasm store engine.
pub struct WasmPluginStoreData {
    pub current_plugin_id: u64,
    pub validation_token: u64,
    pub enforcer: Arc<CentralizedCapabilityEnforcer>,
}

pub struct FerrumHostCallBinder;

impl FerrumHostCallBinder {
    /// Safe layout registration loop tying raw Wasm runtime calls to our host zero-copy capability enforcer matrix.
    pub fn bind_host_abi_primitives(
        linker: &mut Linker<WasmPluginStoreData>,
    ) -> Result<(), wasmtime::Error> {
        // Expose a fast zero-copy invoke primitive to the Wasm engine: __ferrum_abi_invoke(ptr, len) -> u64
        linker.func_wrap(
            "ferrum",
            "__ferrum_abi_invoke",
            |mut caller: Caller<'_, WasmPluginStoreData>, ptr: u32, len: u32| -> u64 {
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
                let header = match unsafe { ferrum_ipc_protocol::codec::deserialize_header(packet_bytes) } {
                    Ok(h) => h,
                    Err(_) => return 0,
                };

                // 4. Force strict identity containment validations to avoid cross-module token hijacking attacks
                let data = caller.data();
                if header.plugin_id != data.current_plugin_id || header.token != data.validation_token {
                    return 0;
                }

                // 5. Fallback/Mock layer linking out logic checks. In your complete runtime loop,
                // this matches required bits based on the parsed target string command parameters.
                let required_capability_bit = 1 << 0; // Default lock check flag matrix

                // We verify privileges synchronously by creating a block context against the async executor
                let is_authorized = tokio::runtime::Handle::current().block_on(async {
                    data.enforcer.verify_action_privilege(&header, required_capability_bit).await
                });

                if !is_authorized {
                    return 0; // Capability violation detected -> Instant silent abort
                }

                // Pack a mock success pointer token response back to the guest instance registers (upper 32 bits = ptr, lower = len)
                let success_response_ptr = ptr as u64;
                let success_response_len = len as u64;
                (success_response_ptr << 32) | success_response_len
            },
        )?;

        Ok(())
    }
}

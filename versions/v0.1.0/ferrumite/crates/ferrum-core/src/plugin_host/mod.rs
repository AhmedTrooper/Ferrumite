pub mod host_calls;

use crate::plugin_host::host_calls::{FerrumHostCallBinder, WasmPluginStoreData};
use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use ferrum_ipc_protocol::messages::{MessageHeader, MessageType};
use std::sync::Arc;
use wasmtime::{Config, Engine, Linker, Module, Store};

pub async fn run_plugin_host_loop(router: Arc<FerrumIpcRouter>) -> Result<(), Box<dyn std::error::Error>> {
    println!("Plugin Process: Initializing Wasmtime execution engine...");
    
    // 1. Setup Wasmtime Engine
    let mut config = Config::new();
    config.async_support(true);
    let engine = Engine::new(&config)?;
    
    // 2. Main Event Loop
    while let Some((_identity, packet)) = router.next_message().await {
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size { continue; }
        
        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            let payload = &packet[header_size..];
            
            match header.msg_type {
                MessageType::LoadPlugin => {
                    println!("[Plugin Host] Received LoadPlugin request (len: {} bytes)", payload.len());
                    // In a real framework, we'd compile and instantiate the Wasm module here.
                    // For now, we simulate success back to Main process.
                    let response_header = MessageHeader::new(MessageType::CommandResponse, header.sequence_id, 0, 0, 15);
                    let _ = router.dispatch_packet(ProcessIdentity::Main, &response_header, b"PLUGIN_LOAD_ACK").await;
                }
                MessageType::PluginCommand => {
                    println!("[Plugin Host] Executing Plugin Command...");
                    // Run Wasm function here
                    let response_header = MessageHeader::new(MessageType::CommandResponse, header.sequence_id, 0, 0, 18);
                    let _ = router.dispatch_packet(ProcessIdentity::Main, &response_header, b"Wasm Result: 42.0").await;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

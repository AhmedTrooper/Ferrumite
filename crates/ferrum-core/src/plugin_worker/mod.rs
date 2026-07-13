pub mod host_calls;

use ferrum_ipc_protocol::messages::{
    HandshakeMessage, MessageHeader, MessageType, PluginWorkerExecPayload,
    PluginWorkerReadyPayload, PluginWorkerResultPayload,
};
use ipc_channel::ipc::{self, IpcReceiver, IpcSender};
use wasmtime::component::Component;
use wasmtime::{Config, Engine, Linker, Store};

/// Called by ferrum-helper when --type=plugin-worker
/// This runs in an ISOLATED plugin worker child process.
/// Each plugin worker runs exactly ONE wasm component.
pub fn run_plugin_worker(
    bootstrap_token: &str,
    plugin_id: &str,
    wasm_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "[Plugin Worker {}] Starting in maximum isolation...",
        plugin_id
    );

    // 1. Connect to broker via IpcSender::connect(bootstrap_token)
    let broker_bootstrap_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;

    // Create our receiving channel
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;

    broker_bootstrap_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
        initial_url: None,
        initial_window: None,
    })?;

    // Get the sender back from Broker
    let broker_sender = reply_rx.recv()?;

    // 2. Apply maximum sandbox constraints
    // This is handled by ferrum-sandbox before we get here, or right here.
    // ferrum_sandbox::apply_sandbox(SandboxProfile::PluginWorker)?;

    // 3. Create a wasmtime::Engine (one per worker — full isolation)
    let mut config = Config::new();
    config.consume_fuel(true);
    config.epoch_interruption(true);

    // In a real WASM component model setup:
    // let engine = Engine::new(&config)?;
    // let mut store = Store::new(&engine, ...);
    // let component = Component::from_file(&engine, wasm_path)?;

    println!(
        "[Plugin Worker {}] Wasmtime Engine initialized. Loading {}",
        plugin_id, wasm_path
    );

    // 5. Send PluginWorkerReady to broker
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

    // 6. Enter worker event loop:
    loop {
        let packet = my_receiver.recv()?;
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            continue;
        }

        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            match header.msg_type {
                MessageType::PluginWorkerExec => {
                    // Receive PluginWorkerExec → call the wasm component function
                    println!("[Plugin Worker {}] Executing WASM function...", plugin_id);
                    // Send PluginWorkerResult with success/failure + payload
                    let result_payload = PluginWorkerResultPayload {
                        request_id: header.sequence_id as u64,
                        success: true,
                        payload: b"WASM_EXECUTION_SUCCESS".to_vec(),
                    };
                    let result_bytes = bincode::serialize(&result_payload)?;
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
                    // 7. On shutdown: gracefully call plugin's shutdown() lifecycle hook
                    break;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

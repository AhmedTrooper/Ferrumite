use ferrum_ipc_protocol::messages::{
    ChannelGrantPayload, HandshakeMessage, MessageHeader, MessageType, PluginSpawnPayload,
};
use ipc_channel::ipc::{self, IpcOneShotServer, IpcReceiver, IpcSender};
use std::collections::HashMap;

/// Called by ferrum-helper when --type=plugin-broker
/// This runs in the Plugin Broker child process.
pub fn run_plugin_broker(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[Plugin Broker] Starting isolated Plugin Broker process.");

    // 1. Connect to main via IpcSender::connect(bootstrap_token)
    let main_bootstrap_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;

    // Create our receiving channel
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;

    main_bootstrap_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
        initial_url: None,
        initial_window: None,
    })?;

    // Get the sender back from Main
    let main_sender = reply_rx.recv()?;

    println!("[Plugin Broker] Handshake complete, entering event loop.");

    // We manage a list of plugin workers.
    // In a real implementation, we would store PIDs and IpcSenders to each worker here.
    let workers: HashMap<String, u32> = HashMap::new();
    let renderer_endpoint: Option<IpcSender<Vec<u8>>> = None;
    let gpu_endpoint: Option<IpcSender<Vec<u8>>> = None;

    // 3. Enter broker event loop:
    loop {
        let packet = my_receiver.recv()?;
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            continue;
        }

        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            match header.msg_type {
                MessageType::ChannelGrant => {
                    println!("[Plugin Broker] Received ChannelGrant.");
                    // Extract payload
                }
                MessageType::PluginSpawn => {
                    println!("[Plugin Broker] Spawning PluginWorker child process...");
                    // Extract payload and spawn a new process (simulated)
                    // Let's assume we spawned it. Send response back.
                    let response_header = MessageHeader::new(
                        MessageType::PluginSpawned,
                        header.sequence_id,
                        header.plugin_id,
                        0,
                        0,
                    );
                    let response_bytes =
                        ferrum_ipc_protocol::codec::serialize_header(&response_header);
                    let _ = main_sender.send(response_bytes.to_vec());
                }
                MessageType::PluginCommand => {
                    println!("[Plugin Broker] Routing PluginCommand to Worker.");
                    // Route to specific worker...
                }
                MessageType::PluginKill => {
                    println!("[Plugin Broker] Killing specific PluginWorker.");
                }
                MessageType::Shutdown => {
                    println!("[Plugin Broker] Shutting down all workers and exiting.");
                    break;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

use ferrum_ipc_protocol::messages::{GpuInitPayload, HandshakeMessage, MessageHeader, MessageType};
use ipc_channel::ipc::{self, IpcOneShotServer, IpcReceiver, IpcSender};
use std::sync::Arc;

/// Called by ferrum-helper when --type=gpu
/// This runs in the GPU child process, NOT in main.
pub fn run_gpu_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[GPU Node] Starting isolated Hardware framework process.");

    // 1. Connect to main via IpcSender::connect(bootstrap_token)
    let broker_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;

    // Create our receiving channel
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;

    broker_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;

    // Get the sender back from Main
    let main_sender = reply_rx.recv()?;

    println!("[GPU Node] Handshake complete, entering event loop.");

    // 4. Enter the GPU event loop:
    loop {
        let packet = my_receiver.recv()?;
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            continue;
        }

        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            match header.msg_type {
                MessageType::GpuInit => {
                    println!("[GPU Node] Initializing RenderApi with window handle.");
                    // Send GpuReadyForFrame when done
                    let response_header = MessageHeader::new(
                        MessageType::GpuReadyForFrame,
                        header.sequence_id,
                        0,
                        0,
                        0,
                    );
                    let response_bytes =
                        ferrum_ipc_protocol::codec::serialize_header(&response_header);
                    let _ = main_sender.send(response_bytes.to_vec());
                }
                MessageType::GpuCompositeFrame => {
                    // Receive GpuCompositeFrame → read frame from shm → composite
                    println!("[GPU Node] Executing Hardware Command: Compositing frame.");
                    // Send GpuFramePresented when done
                    let response_header = MessageHeader::new(
                        MessageType::GpuFramePresented,
                        header.sequence_id,
                        0,
                        0,
                        0,
                    );
                    let response_bytes =
                        ferrum_ipc_protocol::codec::serialize_header(&response_header);
                    let _ = main_sender.send(response_bytes.to_vec());
                }
                MessageType::GpuResize => {
                    println!("[GPU Node] Resizing GPU surface.");
                }
                MessageType::Shutdown => {
                    println!("[GPU Node] Shutting down.");
                    break;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

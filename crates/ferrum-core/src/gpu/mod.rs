use ferrum_ipc_protocol::messages::{HandshakeMessage, MessageHeader, MessageType};
use ipc_channel::ipc::{self, IpcReceiver, IpcSender};

/// Called by ferrum-helper when --type=gpu.
/// This runs in the GPU child process (separate OS process from Main and
/// Renderer), as required by the 4-process topology in `process.model §1`.
///
/// Honest implementation status:
/// the GPU process currently **does NOT actually composite**. It acts as a
/// supervision no-op — it consumes the IPC messages Main dispatches
/// (`GpuInit`, `GpuCompositeFrame`, `GpuResize`, `Shutdown`) and replies
/// with the protocol-defined `GpuReadyForFrame` / `GpuFramePresented`
/// acknowledgments so Main's run-loop doesn't block waiting on a peer
/// that never responds. Actual frame compositing happens in **Main** via
/// the softbuffer blit described in `app.rs::RedrawRequested`.
///
/// The migration to a real compositor (`WindowRenderingContext` inside the
/// helper process, replacing the offscreen-SoftwareRenderingContext +
/// SHM + softbuffer pipeline) is the architectural change tracked in
/// `process.model §11 Issue #1`. It is deliberately deferred — it
/// requires relocating the winit EventLoop into the renderer helper and
/// passing the GPU surface handle across process boundaries at boot.
pub fn run_gpu_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[GPU Node] Starting (stub compositor).");

    let broker_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;

    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;

    broker_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;

    let main_sender = reply_rx.recv()?;
    println!("[GPU Node] Handshake complete, entering stub event loop.");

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
            // Acknowledge so Main's run_loop can proceed; we don't bind
            // a real compositor yet (see the doc comment on this fn).
            MessageType::GpuInit => {
                let reply =
                    MessageHeader::new(MessageType::GpuReadyForFrame, header.sequence_id, 0, 0, 0);
                let bytes = ferrum_ipc_protocol::codec::serialize_header(&reply);
                let _ = main_sender.send(bytes.to_vec());
            }
            MessageType::GpuCompositeFrame => {
                let reply =
                    MessageHeader::new(MessageType::GpuFramePresented, header.sequence_id, 0, 0, 0);
                let bytes = ferrum_ipc_protocol::codec::serialize_header(&reply);
                let _ = main_sender.send(bytes.to_vec());
            }
            MessageType::GpuResize | MessageType::GpuError => {
                // No-op until real compositor lands.
            }
            MessageType::Shutdown => {
                println!("[GPU Node] Shutting down.");
                break;
            }
            _ => {}
        }
    }

    Ok(())
}

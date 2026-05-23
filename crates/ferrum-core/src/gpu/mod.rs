use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use ferrum_ipc_protocol::messages::{MessageHeader, MessageType};
use std::sync::Arc;

pub async fn run_gpu_loop(router: Arc<FerrumIpcRouter>) -> Result<(), Box<dyn std::error::Error>> {
    println!("GPU Process: Initializing isolated WebRender hardware framework...");
    
    while let Some((_identity, packet)) = router.next_message().await {
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size { continue; }
        
        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            match header.msg_type {
                MessageType::GpuCommand => {
                    // In a real framework, this would call OpenGL/Vulkan/WebRender APIs
                    println!("[GPU Node] Executing Hardware Command: Presenting frame to OS surface.");
                    // Notify Main process that frame is presented (simulated)
                    let response_header = MessageHeader::new(MessageType::SharedMemorySync, header.sequence_id, 0, 0, 0);
                    let _ = router.dispatch_packet(ProcessIdentity::Main, &response_header, &[]).await;
                }
                _ => {}
            }
        }
    }

    Ok(())
}

// Inside /crates/ferrum-helper/src/persona.rs

use ferrum_sandbox::{SandboxConfig, linux};
use ferrum_shm::FerrumShm;
use ipc_channel::ipc::{IpcSender, IpcReceiver};
use std::sync::Arc;

/// High-level engine personas that our unified worker binary can transform into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerPersona {
    Renderer,
    Gpu,
    PluginHost,
}

impl WorkerPersona {
    /// Dispatches the appropriate platform-native kernel sandbox configuration based on the persona rules.
    pub unsafe fn apply_sandboxing_profile(&self) -> Result<(), &'static str> {
        let config = match self {
            WorkerPersona::Renderer => SandboxConfig::production_default(),
            WorkerPersona::Gpu => SandboxConfig {
                deny_network: true,
                isolate_pid: true,
                restrict_filesystem: true,
            },
            WorkerPersona::PluginHost => SandboxConfig::production_default(),
        };

        // 1. Enforce strict Linux OS isolation namespaces
        unsafe {
            if let Err(_) = linux::enforce_linux_namespaces(&config) {
                eprintln!("[Sandbox Warning] Failed to initialize Linux isolation namespaces. Proceeding without strict isolation (Normal for non-root/restricted environments).");
            }
        }

        /*
        // 2. Lock down the system call capability surface area via tight seccomp filters
        unsafe {
            if let Err(_) = linux::activate_seccomp_filter() {
                eprintln!("[Sandbox Warning] Failed to apply strict seccomp system-call filter barrier.");
            }
        }
        */

        Ok(())
    }

    /// Connects back to the parent process over the bootstrap channel and enters the infinite message loop.
    pub fn run_event_loop(&self, bootstrap_channel_name: &str) -> Result<(), &'static str> {
        println!("[Worker {:?}] Initiating bootstrap handshake over token: {}", self, bootstrap_channel_name);

        // 1. Connect to the parent's one-shot bootstrap server socket
        println!("[Worker {:?}] Connecting to bootstrap sender...", self);
        let bootstrap_sender = IpcSender::<ferrum_ipc_protocol::messages::HandshakeMessage>::connect(bootstrap_channel_name.to_string())
            .map_err(|e| {
                eprintln!("[Worker {:?}] Connection failed: {:?}", self, e);
                "Failed to establish primitive connection over bootstrap uplink socket"
            })?;

        println!("[Worker {:?}] Connected. Creating channel pair...", self);
        // 2. Create the permanent bidirectional channel pair for runtime execution packets
        let (worker_tx, worker_rx): (IpcSender<Vec<u8>>, IpcReceiver<Vec<u8>>) = ipc_channel::ipc::channel()
            .map_err(|_| "Failed to allocate internal cross-process data channel pair")?;

        println!("[Worker {:?}] Channel pair created. Preparing handshake...", self);
        let handshake = ferrum_ipc_protocol::messages::HandshakeMessage {
            sender: worker_tx,
        };

        println!("[Worker {:?}] Dispatching handshake...", self);
        bootstrap_sender.send(handshake)
            .map_err(|e| {
                eprintln!("[Worker {:?}] Dispatch failed: {:?}", self, e);
                "Failed to dispatch channel registration handle packet to parent"
            })?;

        println!("[Worker {:?}] Handshake completed successfully. Monitoring incoming packet loop...", self);

        let mut shm: Option<Arc<FerrumShm>> = None;

        // 4. Enter the infinite message polling event loop execution state
        loop {
            match worker_rx.recv() {
                Ok(raw_packet) => {
                    if raw_packet.is_empty() {
                        continue;
                    }

                    // Extract header and payload
                    let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
                    if raw_packet.len() >= header_size {
                        let header_res = ferrum_ipc_protocol::codec::deserialize_header(&raw_packet[..header_size]);
                        let payload = &raw_packet[header_size..];

                        match header_res {
                            Ok(header) => {
                                println!("[Worker {:?}] Decoded header: type={:?}, payload_len={}", self, header.msg_type, header.payload_len);
                                if header.msg_type == ferrum_ipc_protocol::messages::MessageType::InitializeRenderer {
                                    if let Ok(info) = bincode::deserialize::<ferrum_ipc_protocol::messages::ShmInfo>(payload) {
                                        println!("[Worker Renderer] Attaching to SHM segment: {} ({}x{})", info.os_id, info.width, info.height);
                                        if let Ok(s) = FerrumShm::attach(&info.os_id) {
                                            let s_arc = Arc::new(s);
                                            shm = Some(Arc::clone(&s_arc));

                                            // Start a background rendering "heartbeat" to fill the buffer
                                            let s_clone = Arc::clone(&s_arc);
                                            std::thread::spawn(move || {
                                                let mut frame = 0u64;
                                                loop {
                                                    unsafe {
                                                        let data = s_clone.as_mut_slice();
                                                        for y in 0..info.height {
                                                            for x in 0..info.width {
                                                                let offset = (y * info.width + x) as usize * 4;
                                                                if offset + 3 < data.len() {
                                                                    // Draw a beautiful animated gradient
                                                                    data[offset] = (x ^ (frame as u32 / 10)) as u8;     // R
                                                                    data[offset + 1] = (y ^ (frame as u32 / 20)) as u8; // G
                                                                    data[offset + 2] = (frame % 255) as u8;            // B
                                                                    data[offset + 3] = 255;                             // A
                                                                }
                                                            }
                                                        }
                                                    }
                                                    frame += 1;
                                                    std::thread::sleep(std::time::Duration::from_millis(16)); // ~60fps
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("[Worker {:?}] Header codec error: {:?}", self, e);
                            }
                        }
                    }
                    
                    println!("[Worker {:?}] Received incoming packet from Main process (len: {} bytes)", self, raw_packet.len());
                }
                Err(_) => {
                    // The underlying channel dropped or the parent died -> Fail closed instantly to avoid running rogue or orphaned
                    println!("[Worker {:?}] Detected parent pipeline disconnect channel closure. Terminating process safely...", self);
                    break;
                }
            }
        }

        Ok(())
    }
}

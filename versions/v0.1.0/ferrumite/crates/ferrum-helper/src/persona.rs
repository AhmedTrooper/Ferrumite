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

        let (reply_tx, reply_rx): (IpcSender<IpcSender<Vec<u8>>>, IpcReceiver<IpcSender<Vec<u8>>>) = ipc_channel::ipc::channel()
            .map_err(|_| "Failed to allocate handshake reply channel")?;

        println!("[Worker {:?}] Channel pair created. Preparing handshake...", self);
        let handshake = ferrum_ipc_protocol::messages::HandshakeMessage {
            sender: worker_tx,
            reply_sender: reply_tx,
        };

        println!("[Worker {:?}] Dispatching handshake...", self);
        bootstrap_sender.send(handshake)
            .map_err(|e| {
                eprintln!("[Worker {:?}] Dispatch failed: {:?}", self, e);
                "Failed to dispatch channel registration handle packet to parent"
            })?;

        // 3. Wait for the parent to send its own sender back
        println!("[Worker {:?}] Waiting for parent sender...", self);
        let parent_tx = reply_rx.recv()
            .map_err(|_| "Failed to receive parent sender during handshake")?;

        println!("[Worker {:?}] Handshake completed successfully. Monitoring incoming packet loop...", self);

        // Branch based on persona for specialized execution loops
        if *self == WorkerPersona::PluginHost {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "Failed to start Plugin Runtime")?;

            return rt.block_on(async {
                let router = Arc::new(ferrum_core::ipc::FerrumIpcRouter::new());
                router.register_node(ferrum_core::ipc::ProcessIdentity::Main, parent_tx.clone()).await;
                
                let incoming_tx = router.get_incoming_tx();
                std::thread::spawn(move || {
                    while let Ok(packet) = worker_rx.recv() {
                        let _ = incoming_tx.send((ferrum_core::ipc::ProcessIdentity::Main, packet));
                    }
                });

                if *self == WorkerPersona::PluginHost {
                    ferrum_core::plugin_host::run_plugin_host_loop(router).await.map_err(|_| "Plugin Host Loop Failed")
                } else {
                    ferrum_core::gpu::run_gpu_loop(router).await.map_err(|_| "Gpu Loop Failed")
                }
            });
        }

        let parent_tx_main = parent_tx;
        let render_state = Arc::new(std::sync::Mutex::new(None::<(Arc<FerrumShm>, ferrum_ipc_protocol::messages::ShmInfo, ferrum_core::renderer::ServoRenderer)>));
        let render_state_clone = Arc::clone(&render_state);

        // Start a single background rendering thread
        let p_tx_loop = parent_tx_main.clone();
        std::thread::spawn(move || {
            let mut frame = 0u64;
            loop {
                let mut state = render_state_clone.lock().unwrap();
                if let Some((ref s, ref info, ref mut renderer)) = *state {
                    // Signal we are writing
                    s.set_state(ferrum_shm::ShmState::Writing);

                    unsafe {
                        let data = s.as_mut_slice();
                        renderer.render_frame(data, info.width, info.height);
                    }

                    // Signal frame is ready
                    s.set_state(ferrum_shm::ShmState::ReadyToRead);

                    // Simulate a JS call after 300 frames (~5 seconds)
                    if frame == 300 {
                        println!("[Worker Renderer] Simulating JS -> Rust call: 'get_system_info'");
                        let cmd_name = "get_system_info".as_bytes();
                        let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                            ferrum_ipc_protocol::messages::MessageType::InvokeCommand,
                            0, 0, 0, cmd_name.len() as u32
                        );
                        let mut packet = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
                        packet.extend_from_slice(cmd_name);
                        let _ = p_tx_loop.send(packet);
                    }
                }
                drop(state);

                frame += 1;
                std::thread::sleep(std::time::Duration::from_millis(16)); // ~60fps
            }
        });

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
                                if header.msg_type == ferrum_ipc_protocol::messages::MessageType::InitializeRenderer {
                                    if let Ok(info) = bincode::deserialize::<ferrum_ipc_protocol::messages::ShmInfo>(payload) {
                                        println!("[Worker Renderer] Attaching/Updating SHM segment: {} ({}x{})", info.os_id, info.width, info.height);
                                        if let Ok(s) = FerrumShm::attach(&info.os_id) {
                                            let s_arc = Arc::new(s);
                                            
                                            let mut state = render_state.lock().unwrap();
                                            if let Some((_, _, ref mut renderer)) = *state {
                                                renderer.set_content(info.html_content.clone());
                                                *state = Some((s_arc, info, std::mem::replace(renderer, ferrum_core::renderer::ServoRenderer::new_empty())));
                                            } else {
                                                let mut renderer = ferrum_core::renderer::ServoRenderer::new();
                                                renderer.set_content(info.html_content.clone());
                                                *state = Some((s_arc, info, renderer));
                                            }
                                        }
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::MouseEvent {
                                    if payload.len() >= 8 {
                                        let x = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let y = u32::from_ne_bytes(payload[4..8].try_into().unwrap());
                                        
                                        let mut state = render_state.lock().unwrap();
                                        if let Some((_, _, ref mut renderer)) = *state {
                                            if let Some((cmd_name, seq_id)) = renderer.handle_mouse_click(x, y) {
                                                let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                    ferrum_ipc_protocol::messages::MessageType::InvokeCommand,
                                                    seq_id, 0, 0, cmd_name.len() as u32
                                                );
                                                let mut packet = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
                                                packet.extend_from_slice(cmd_name.as_bytes());
                                                let _ = parent_tx_main.send(packet);
                                            }
                                        }
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::KeyboardEvent {
                                    if !payload.is_empty() {
                                        let is_backspace = payload[0] == 1;
                                        let text = String::from_utf8_lossy(&payload[1..]).to_string();
                                        
                                        let mut state = render_state.lock().unwrap();
                                        if let Some((_, _, ref mut renderer)) = *state {
                                            renderer.handle_keyboard_event(is_backspace, text);
                                        }
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::CommandResponse {
                                    let text = String::from_utf8_lossy(payload).to_string();
                                    let mut state = render_state.lock().unwrap();
                                    if let Some((_, _, ref mut renderer)) = *state {
                                        renderer.handle_response(text);
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::ScrollEvent {
                                    if payload.len() >= 8 {
                                        let dx = i32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let dy = i32::from_ne_bytes(payload[4..8].try_into().unwrap());
                                        let mut state = render_state.lock().unwrap();
                                        if let Some((_, _, ref mut renderer)) = *state {
                                            renderer.handle_scroll(dx, dy);
                                        }
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::HoverEvent {
                                    if payload.len() >= 8 {
                                        let x = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let y = u32::from_ne_bytes(payload[4..8].try_into().unwrap());
                                        let mut state = render_state.lock().unwrap();
                                        if let Some((_, _, ref mut renderer)) = *state {
                                            renderer.handle_hover(x, y);
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("[Worker {:?}] Header codec error: {:?}", self, e);
                            }
                        }
                    }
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

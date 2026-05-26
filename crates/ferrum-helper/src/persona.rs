// Inside /crates/ferrum-helper/src/persona.rs

use ferrum_sandbox::{SandboxConfig, linux};
use ferrum_shm::FerrumShm;
use ipc_channel::ipc::{IpcSender, IpcReceiver};
use std::sync::{Arc, mpsc};
use std::time::Duration;

enum RenderCommand {
    Initialize {
        shm: Arc<FerrumShm>,
        info: ferrum_ipc_protocol::messages::ShmInfo,
    },
    MouseEvent {
        x: u32,
        y: u32,
    },
    HoverEvent {
        x: u32,
        y: u32,
    },
    ScrollEvent {
        dx: i32,
        dy: i32,
    },
    KeyboardEvent {
        is_backspace: bool,
        text: String,
    },
    CommandResponse {
        text: String,
    },
    ResizeEvent {
        width: u32,
        height: u32,
    },
}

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
            WorkerPersona::Renderer => SandboxConfig {
                deny_network: false,
                isolate_pid: true,
                restrict_filesystem: false,
            },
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

        let (render_tx, render_rx) = mpsc::channel::<RenderCommand>();

        // Start a single background rendering thread
        std::thread::spawn(move || {
            let mut renderer: Option<ferrum_core::renderer::ServoRenderer> = None;
            let mut shm: Option<Arc<FerrumShm>> = None;
            let mut size: (u32, u32) = (0, 0);

            loop {
                while let Ok(cmd) = render_rx.try_recv() {
                    match cmd {
                        RenderCommand::Initialize { shm: new_shm, info } => {
                            println!(
                                "[Worker Renderer] Attaching/Updating SHM segment: {} ({}x{})",
                                info.os_id, info.width, info.height
                            );
                            size = (info.width, info.height);
                            shm = Some(new_shm);

                            if let Some(existing) = renderer.as_mut() {
                                existing.resize(info.width, info.height);
                                existing.set_content(info.html_content);
                            } else {
                                match ferrum_core::renderer::ServoRenderer::new(
                                    info.width,
                                    info.height,
                                    info.html_content,
                                ) {
                                    Ok(new_renderer) => {
                                        renderer = Some(new_renderer);
                                    }
                                    Err(err) => {
                                        eprintln!("[Worker Renderer] Servo init failed: {err}");
                                    }
                                }
                            }
                        }
                        RenderCommand::MouseEvent { x, y } => {
                            if let Some(existing) = renderer.as_mut() {
                                existing.handle_mouse_click(x, y);
                            }
                        }
                        RenderCommand::HoverEvent { x, y } => {
                            if let Some(existing) = renderer.as_mut() {
                                existing.handle_hover(x, y);
                            }
                        }
                        RenderCommand::ScrollEvent { dx, dy } => {
                            if let Some(existing) = renderer.as_mut() {
                                existing.handle_scroll(dx, dy);
                            }
                        }
                        RenderCommand::KeyboardEvent { is_backspace, text } => {
                            if let Some(existing) = renderer.as_mut() {
                                existing.handle_keyboard_event(is_backspace, text);
                            }
                        }
                        RenderCommand::CommandResponse { text } => {
                            if let Some(existing) = renderer.as_mut() {
                                existing.handle_response(text);
                            }
                        }
                        RenderCommand::ResizeEvent { width, height } => {
                            size = (width, height);
                            if let Some(existing) = renderer.as_mut() {
                                existing.resize(width, height);
                            }
                        }
                    }
                }

                if let (Some(ref shm), Some(ref mut renderer)) = (shm.as_ref(), renderer.as_mut()) {
                    if size.0 > 0 && size.1 > 0 {
                        shm.set_state(ferrum_shm::ShmState::Writing);
                        unsafe {
                            let data = shm.as_mut_slice();
                            renderer.render_frame(data, size.0, size.1);
                        }
                        shm.set_state(ferrum_shm::ShmState::ReadyToRead);
                    }
                }

                std::thread::sleep(Duration::from_millis(16)); // ~60fps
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
                                        if let Ok(s) = FerrumShm::attach(&info.os_id) {
                                            let _ = render_tx.send(RenderCommand::Initialize {
                                                shm: Arc::new(s),
                                                info,
                                            });
                                        }
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::MouseEvent {
                                    if payload.len() >= 8 {
                                        let x = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let y = u32::from_ne_bytes(payload[4..8].try_into().unwrap());

                                        let _ = render_tx.send(RenderCommand::MouseEvent { x, y });
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::KeyboardEvent {
                                    if !payload.is_empty() {
                                        let is_backspace = payload[0] == 1;
                                        let text = String::from_utf8_lossy(&payload[1..]).to_string();

                                        let _ = render_tx.send(RenderCommand::KeyboardEvent {
                                            is_backspace,
                                            text,
                                        });
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::CommandResponse {
                                    let text = String::from_utf8_lossy(payload).to_string();
                                    let _ = render_tx.send(RenderCommand::CommandResponse { text });
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::ScrollEvent {
                                    if payload.len() >= 8 {
                                        let dx = i32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let dy = i32::from_ne_bytes(payload[4..8].try_into().unwrap());
                                        let _ = render_tx.send(RenderCommand::ScrollEvent { dx, dy });
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::HoverEvent {
                                    if payload.len() >= 8 {
                                        let x = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let y = u32::from_ne_bytes(payload[4..8].try_into().unwrap());
                                        let _ = render_tx.send(RenderCommand::HoverEvent { x, y });
                                    }
                                } else if header.msg_type == ferrum_ipc_protocol::messages::MessageType::ResizeRenderer {
                                    if payload.len() >= 8 {
                                        let width = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                                        let height = u32::from_ne_bytes(payload[4..8].try_into().unwrap());
                                        let _ = render_tx.send(RenderCommand::ResizeEvent { width, height });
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

// Inside /crates/ferrum-core/src/lib.rs

pub mod app_process;
pub mod gpu;
pub mod host;
pub mod ipc;
pub mod plugin_host;
pub mod plugin_worker;
pub mod renderer;

use crate::host::FerrumHostManager;
use crate::host::enforcer::CentralizedCapabilityEnforcer;
use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use std::sync::Arc;
use tokio::sync::Notify;

/// Global Engine Framework Core Orchestrator running inside the Main process block.
pub struct FerrumEngineCore {
    router: Arc<FerrumIpcRouter>,
    enforcer: Arc<CentralizedCapabilityEnforcer>,
    host_manager: FerrumHostManager,
    shutdown_notifier: Arc<Notify>,
    config: Arc<crate::host::config::FerrumConfig>,
}

impl FerrumEngineCore {
    /// Bootstraps the complete multi-process asynchronous engine architecture.
    pub fn bootstrap() -> Result<Self, Box<dyn std::error::Error>> {
        let router = Arc::new(FerrumIpcRouter::new());
        let config = Arc::new(crate::host::config::FerrumConfig::load());
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new(
            config.permissions.clone(),
        ));
        let host_manager = FerrumHostManager::new(Arc::clone(&router), Arc::clone(&enforcer));
        let shutdown_notifier = Arc::new(Notify::new());

        Ok(Self {
            router,
            enforcer,
            host_manager,
            shutdown_notifier,
            config,
        })
    }

    /// Spawns the standard 3 isolated process architecture layers securely.
    pub async fn launch_sandboxed_workers(
        &self,
        helper_binary_path: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        println!("[Main Process] Bootstrapping isolated child processes...");

        self.host_manager
            .spawn_isolated_node(helper_binary_path, ProcessIdentity::Renderer)
            .await?;
        self.host_manager
            .spawn_isolated_node(helper_binary_path, ProcessIdentity::Gpu)
            .await?;
        self.host_manager
            .spawn_isolated_node(helper_binary_path, ProcessIdentity::PluginBroker)
            .await?;

        println!("[Main Process] All 3 isolated process sandboxes initialized securely.");
        Ok(())
    }

    /// Runs the underlying asynchronous engine loop thread, keeping the process mesh active
    /// until an explicit termination event is triggered.
    pub async fn run_loop(&self) {
        println!("[Main Process] High-frequency framework event matrix active.");

        let router = Arc::clone(&self.router);
        let shutdown = Arc::clone(&self.shutdown_notifier);

        // Periodic Framework Heartbeat (Emitting events to UI)
        let router_heartbeat = Arc::clone(&self.router);
        tokio::spawn(async move {
            let mut count = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                count += 1;
                let _ = router_heartbeat
                    .emit_event(
                        "heartbeat".to_string(),
                        serde_json::json!({ "tick": count, "uptime": count * 2 }),
                    )
                    .await;
            }
        });

        // Periodic Zero-Copy Binary Event (Emitting theme color pulses to UI)
        let router_binary = Arc::clone(&self.router);
        tokio::spawn(async move {
            let colors = vec![
                vec![67, 97, 238],  // HSL tailored primary blue: #4361ee
                vec![247, 37, 133], // Hot pink: #f72585
                vec![114, 9, 183],  // Deep purple: #7209b7
                vec![58, 12, 163],  // Royal indigo: #3a0ca3
                vec![76, 201, 240], // Neon cyan: #4cc9f0
                vec![241, 90, 34],  // Vibrant orange: #f15a22
            ];
            let mut index = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let color = &colors[index % colors.len()];
                let _ = router_binary
                    .emit_binary_event("color_pulse".to_string(), color.clone())
                    .await;
                index += 1;
            }
        });

        tokio::select! {
            _ = shutdown.notified() => {
                println!("[Main Process] Teardown intercept triggered. Purging node tracking queues...");
            }
            _ = async {
                while let Some((identity, packet)) = router.next_message().await {
                    let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
                    if packet.len() >= header_size {
                        if let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
                            let payload = &packet[header_size..];

                            match header.msg_type {
                                ferrum_ipc_protocol::messages::MessageType::InvokeCommand => {
                                    if let Ok(req) = serde_json::from_slice::<ferrum_ipc_protocol::messages::CommandRequest>(payload) {
                                        let handlers = router.handlers.lock().await;
                                        if let Some(handler) = handlers.get(&req.name) {
                                            println!("[Main Process] Executing internal command handler for: {} with args: {:?}", req.name, req.args);
                                            let result = handler(req.args);
                                            let transport_val = match result {
                                                Ok(val) => serde_json::json!({ "ok": val }),
                                                Err(err) => serde_json::json!({ "err": err }),
                                            };
                                            let response_payload = serde_json::to_vec(&transport_val).unwrap_or_default();

                                            let response_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::CommandResponse,
                                                header.sequence_id,
                                                0, 0,
                                                response_payload.len() as u32
                                            );

                                            let _ = router.dispatch_packet(
                                                ProcessIdentity::Renderer,
                                                &response_header,
                                                &response_payload
                                            ).await;
                                        } else {
                                            println!("[Main Process] Command '{}' not found in Main, delegating to PluginBroker...", req.name);
                                            let plugin_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::PluginCommand,
                                                header.sequence_id,
                                                0, 0,
                                                payload.len() as u32
                                            );

                                            let _ = router.dispatch_packet(
                                                ProcessIdentity::PluginBroker,
                                                &plugin_header,
                                                payload
                                            ).await;
                                        }
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::CommandResponse => {
                                    println!("[Main Process] Routing response from PluginHost back to Renderer...");
                                    let router_clone = Arc::clone(&router);
                                    let header_clone = header;
                                    let payload_vec = payload.to_vec();
                                    tokio::spawn(async move {
                                        let _ = router_clone.dispatch_packet(
                                            ProcessIdentity::Renderer,
                                            &header_clone,
                                            &payload_vec
                                        ).await;
                                    });
                                }
                                ferrum_ipc_protocol::messages::MessageType::GpuCompositeFrame => {
                                    // Forward the renderer's composite
                                    // notification to the GPU helper
                                    // process so it can profile / read
                                    // the SHM. The GPU's reply
                                    // (`GpuFramePresented`) is a
                                    // protocol-level ack so Main's
                                    // run_loop doesn't block on the
                                    // GPU peer.
                                    let router_clone = Arc::clone(&router);
                                    let header_clone = header;
                                    let payload_vec = payload.to_vec();
                                    tokio::spawn(async move {
                                        let _ = router_clone.dispatch_packet(
                                            ProcessIdentity::Gpu,
                                            &header_clone,
                                            &payload_vec
                                        ).await;
                                    });
                                }
                                _ => {
                                    println!("[Main Process] Received message {:?} from {:?}", header.msg_type, identity);
                                    crate::ipc::wake_event_loop();
                                }
                            }
                        }
                    }
                }
            } => {}
        }
    }

    /// Triggers immediate engine termination, cleanly killing all tracking sandboxes.
    #[inline]
    pub fn trigger_shutdown(&self) {
        self.shutdown_notifier.notify_one();
    }

    /// Exposes a public shared hook handle to the centralized host lifecycle manager.
    #[inline]
    pub fn host_manager(&self) -> &FerrumHostManager {
        &self.host_manager
    }

    /// Clones and exposes a shared atomic handle instance of the centralized IPC router mesh network.
    #[inline]
    pub fn router(&self) -> Arc<FerrumIpcRouter> {
        Arc::clone(&self.router)
    }

    /// Exposes a shared hook handle to the centralized capability enforcer matrix.
    #[inline]
    pub fn enforcer(&self) -> &CentralizedCapabilityEnforcer {
        &self.enforcer
    }

    /// Exposes a shared atomic handle instance of the centralized application configuration.
    #[inline]
    pub fn config(&self) -> Arc<crate::host::config::FerrumConfig> {
        Arc::clone(&self.config)
    }
}

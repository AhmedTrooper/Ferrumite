// Inside /crates/ferrum-core/src/lib.rs

pub mod host;
pub mod ipc;
pub mod plugin_host;
pub mod renderer;
pub mod gpu;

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
}

impl FerrumEngineCore {
    /// Bootstraps the complete multi-process asynchronous engine architecture.
    pub fn bootstrap() -> Result<Self, Box<dyn std::error::Error>> {
        let router = Arc::new(FerrumIpcRouter::new());
        let enforcer = Arc::new(CentralizedCapabilityEnforcer::new());
        let host_manager = FerrumHostManager::new(Arc::clone(&router), Arc::clone(&enforcer));
        let shutdown_notifier = Arc::new(Notify::new());

        Ok(Self {
            router,
            enforcer,
            host_manager,
            shutdown_notifier,
        })
    }

    /// Spawns the standard 3 isolated process architecture layers securely.
    pub async fn launch_sandboxed_workers(
        &self,
        helper_binary_path: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // 1. Fire up the isolated Renderer node context
        self.host_manager
            .spawn_isolated_node(helper_binary_path, ProcessIdentity::Renderer).await?;

        // 2. Fire up the isolated hardware acceleration GPU node context
        self.host_manager
            .spawn_isolated_node(helper_binary_path, ProcessIdentity::Gpu).await?;

        // 3. Fire up the isolated WebAssembly runtime Plugin Host context
        self.host_manager
            .spawn_isolated_node(helper_binary_path, ProcessIdentity::PluginHost).await?;

        println!("[Main Process] All 3 isolated child sandboxes initialized and tracking cleanly.");
        Ok(())
    }

    /// Runs the underlying asynchronous engine loop thread, keeping the process mesh active
    /// until an explicit termination event is triggered.
    pub async fn run_loop(&self) {
        println!("[Main Process] High-frequency framework event matrix active.");

        let router = Arc::clone(&self.router);
        let shutdown = Arc::clone(&self.shutdown_notifier);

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
                                    if let Ok(cmd_name) = String::from_utf8(payload.to_vec()) {
                                        let handlers = router.handlers.lock().await;
                                        if let Some(handler) = handlers.get(&cmd_name) {
                                            println!("[Main Process] Executing internal command handler for: {}", cmd_name);
                                            let response_payload = handler(vec![]);
                                            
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
                                            println!("[Main Process] Command '{}' not found in Main, delegating to PluginHost...", cmd_name);
                                            // MATCH: UI -> Main -> PluginHost
                                            let plugin_header = ferrum_ipc_protocol::messages::MessageHeader::new(
                                                ferrum_ipc_protocol::messages::MessageType::PluginCommand,
                                                header.sequence_id,
                                                0, 0,
                                                payload.len() as u32
                                            );

                                            let _ = router.dispatch_packet(
                                                ProcessIdentity::PluginHost,
                                                &plugin_header,
                                                payload
                                            ).await;
                                        }
                                    }
                                }
                                ferrum_ipc_protocol::messages::MessageType::CommandResponse => {
                                    // MATCH: PluginHost -> Main -> Renderer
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
                                _ => {
                                    println!("[Main Process] Received message {:?} from {:?}", header.msg_type, identity);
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
}

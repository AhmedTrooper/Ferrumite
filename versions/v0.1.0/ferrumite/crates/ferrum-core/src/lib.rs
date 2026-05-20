// Inside /crates/ferrum-core/src/lib.rs

pub mod host;
pub mod ipc;
pub mod plugin_host;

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

        // We poll asynchronously against our exit guard notification handle
        self.shutdown_notifier.notified().await;

        println!("[Main Process] Teardown intercept triggered. Purging node tracking queues...");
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

// Inside /crates/ferrum-core/src/host/mod.rs

pub mod enforcer;

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use std::process::{Command, Child};
use std::sync::Arc;

/// Operational errors encountered during child process spawning and handle bootstrapping.
#[derive(Debug)]
pub enum HostManagerError {
    BinarySpawnFailed,
    BootstrapLinkFailed,
    NodeRegistrationFailed,
}

/// The master multi-process lifecycle manager running natively inside the Main process loop.
pub struct FerrumHostManager {
    router: Arc<FerrumIpcRouter>,
    enforcer: Arc<CentralizedCapabilityEnforcer>,
    active_workers: std::sync::Mutex<Vec<Child>>,
}

impl FerrumHostManager {
    /// Instantiates the central multi-process manager.
    pub fn new(router: Arc<FerrumIpcRouter>, enforcer: Arc<CentralizedCapabilityEnforcer>) -> Self {
        Self {
            router,
            enforcer,
            active_workers: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Spawns an isolated child process node, linking it securely back to the central IPC mesh.
    pub fn spawn_isolated_node(
        &self,
        helper_binary_path: &str,
        persona: ProcessIdentity,
    ) -> Result<(), HostManagerError> {
        // 1. Establish the one-shot OS server bootstrap descriptor link
        let (bootstrap_name, _server) = FerrumIpcRouter::create_bootstrap_link()
            .map_err(|_| HostManagerError::BootstrapLinkFailed)?;

        // 2. Map the structural ProcessIdentity to its matching CLI execution argument token
        let persona_flag = match persona {
            ProcessIdentity::Renderer => "--type=renderer",
            ProcessIdentity::Gpu => "--type=gpu",
            ProcessIdentity::PluginHost => "--type=plugin-host",
            ProcessIdentity::Main => return Err(HostManagerError::BinarySpawnFailed),
        };

        // 3. Execute the child process fork under our multi-process helper binary target
        let child = Command::new(helper_binary_path)
            .arg(persona_flag)
            .arg(format!("--bootstrap-channel={}", bootstrap_name))
            .spawn()
            .map_err(|_| HostManagerError::BinarySpawnFailed)?;

        // 4. Log the active child handle to allow clean process termination scoping later
        let mut workers = self.active_workers.lock().unwrap();
        workers.push(child);

        Ok(())
    }

    /// Accesses the global cryptographic capability gatekeeper matrix context instance handle.
    #[inline]
    pub fn enforcer(&self) -> &CentralizedCapabilityEnforcer {
        &self.enforcer
    }

    /// Accesses the centralized cross-process binary layout transport router instance handle.
    #[inline]
    pub fn router(&self) -> &FerrumIpcRouter {
        &self.router
    }
}

impl Drop for FerrumHostManager {
    /// Automatic clean tracking teardown: guarantees that if the Main process shuts down or crashes,
    /// every single isolated worker process node is immediately killed to prevent orphan leaks.
    fn drop(&mut self) {
        if let Ok(mut workers) = self.active_workers.lock() {
            for mut child in workers.drain(..) {
                let _ = child.kill();
            }
        }
    }
}

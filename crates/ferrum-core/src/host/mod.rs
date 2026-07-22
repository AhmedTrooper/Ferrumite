// Inside /crates/ferrum-core/src/host/mod.rs

pub mod config;
pub mod enforcer;

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use std::process::{Child, Command};
use std::sync::Arc;

/// Operational errors encountered during child process spawning and handle bootstrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostManagerError {
    BinarySpawnFailed,
    BootstrapLinkFailed,
}

impl std::fmt::Display for HostManagerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostManagerError::BinarySpawnFailed => {
                write!(f, "Failed to spawn child worker process binary target")
            }
            HostManagerError::BootstrapLinkFailed => write!(
                f,
                "Failed to instantiate operating system bootstrap channel links"
            ),
        }
    }
}

impl std::error::Error for HostManagerError {}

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
    pub async fn spawn_isolated_node(
        &self,
        helper_binary_path: &str,
        persona: ProcessIdentity,
    ) -> Result<(), HostManagerError> {
        // 1. Establish the one-shot OS server bootstrap descriptor link
        let (bootstrap_name, server) = FerrumIpcRouter::create_bootstrap_link()
            .map_err(|_| HostManagerError::BootstrapLinkFailed)?;

        // 2. Map the structural ProcessIdentity to its matching CLI execution argument token
        let persona_flag = match persona {
            ProcessIdentity::Renderer => "--type=renderer",
            ProcessIdentity::Gpu => "--type=gpu",
            ProcessIdentity::PluginBroker => "--type=plugin-broker",
            ProcessIdentity::App => "--type=app",
            ProcessIdentity::Main => return Err(HostManagerError::BinarySpawnFailed),
        };

        // 3. Execute the child process fork under our multi-process helper binary target
        let child = Command::new(helper_binary_path)
            .arg(persona_flag)
            .arg(format!("--bootstrap-channel={}", bootstrap_name))
            .spawn()
            .map_err(|_| HostManagerError::BinarySpawnFailed)?;

        // 4. Block synchronously on the server socket until the child connects and passes its runtime transmission channel
        // We use spawn_blocking here because ipc-channel's accept() is a blocking OS call.
        println!("[Main Process] Waiting for handshake from {:?}...", persona);
        let handshake = tokio::task::spawn_blocking(move || {
            let (_, handshake) = server.accept().map_err(|e| {
                eprintln!(
                    "[Main Process] Error accepting handshake for {:?}: {:?}",
                    persona, e
                );
                HostManagerError::BootstrapLinkFailed
            })?;
            Ok::<ferrum_ipc_protocol::messages::HandshakeMessage, HostManagerError>(handshake)
        })
        .await
        .map_err(|e| {
            eprintln!(
                "[Main Process] Panic/Join error during handshake for {:?}: {:?}",
                persona, e
            );
            HostManagerError::BootstrapLinkFailed
        })??;

        // 5. Extract the unmanaged OS file descriptor channel handle sent by the child
        let child_tx_channel = handshake.sender;
        let reply_sender = handshake.reply_sender;

        // 6. Create the parent receiver for this specific child node
        let (parent_tx, parent_rx): (
            ipc_channel::ipc::IpcSender<Vec<u8>>,
            ipc_channel::ipc::IpcReceiver<Vec<u8>>,
        ) = ipc_channel::ipc::channel().map_err(|e| {
            eprintln!(
                "[Main Process] Error creating parent channel for {:?}: {:?}",
                persona, e
            );
            HostManagerError::BootstrapLinkFailed
        })?;

        // 7. Send our parent sender back to the child so it can talk to us
        reply_sender.send(parent_tx).map_err(|e| {
            eprintln!(
                "[Main Process] Error sending parent sender back to {:?}: {:?}",
                persona, e
            );
            HostManagerError::BootstrapLinkFailed
        })?;

        // 8. Securely execute the asynchronous router registration task
        self.router.register_node(persona, child_tx_channel).await;

        // 9. Spawn a background listener for this child's messages
        let incoming_tx = self.router.get_incoming_tx();
        tokio::task::spawn_blocking(move || {
            while let Ok(packet) = parent_rx.recv() {
                if incoming_tx.blocking_send((persona, packet)).is_err() {
                    break;
                }
            }
            println!("[Main Process] Listener for {:?} terminated.", persona);
        });

        // 10. Log the active child handle to allow clean process termination scoping later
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

// Inside /crates/ferrum-core/src/host/mod.rs

pub mod config;
pub mod enforcer;
pub mod identifiers;

use crate::host::enforcer::CentralizedCapabilityEnforcer;
use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use std::process::{Child, Command};
use std::sync::Arc;

/// Defines failures during child process initialization to handle bootstrap and spawning errors.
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

/// Manages the multi-process lifecycle and tracks active child workers to prevent orphan processes.
pub struct FerrumHostManager {
    router: Arc<FerrumIpcRouter>,
    enforcer: Arc<CentralizedCapabilityEnforcer>,
    active_workers: std::sync::Mutex<Vec<Child>>,
}

impl FerrumHostManager {
    /// Initializes the host manager with the routing and capability enforcement dependencies.
    pub fn new(router: Arc<FerrumIpcRouter>, enforcer: Arc<CentralizedCapabilityEnforcer>) -> Self {
        Self {
            router,
            enforcer,
            active_workers: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Spawns an isolated child process and bootstraps its IPC connection back to the main router.
    pub async fn spawn_isolated_node(
        &self,
        helper_binary_path: &str,
        persona: ProcessIdentity,
    ) -> Result<(), HostManagerError> {
        // Establish the one-shot OS server bootstrap descriptor link to initialize IPC.
        let (bootstrap_name, server) = FerrumIpcRouter::create_bootstrap_link()
            .map_err(|_| HostManagerError::BootstrapLinkFailed)?;

        // Map the ProcessIdentity to its matching CLI execution argument token to configure the child process type.
        let persona_flag = match persona {
            ProcessIdentity::Renderer => "--type=renderer",
            ProcessIdentity::Gpu => "--type=gpu",
            ProcessIdentity::PluginBroker => "--type=plugin-broker",
            ProcessIdentity::App => "--type=app",
            ProcessIdentity::Main => return Err(HostManagerError::BinarySpawnFailed),
        };

        // Execute the child process fork to start the worker node.
        let child = Command::new(helper_binary_path)
            .arg(persona_flag)
            .arg(format!("--bootstrap-channel={}", bootstrap_name))
            .spawn()
            .map_err(|_| HostManagerError::BinarySpawnFailed)?;

        // Block synchronously until the child connects to establish the transmission channel securely.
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

        // Extract the channel handle sent by the child to communicate with it.
        let child_tx_channel = handshake.sender;
        let reply_sender = handshake.reply_sender;

        // Create the parent receiver to listen for messages from this specific child node.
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

        // Send our parent sender back to the child to establish a bidirectional connection.
        reply_sender.send(parent_tx).map_err(|e| {
            eprintln!(
                "[Main Process] Error sending parent sender back to {:?}: {:?}",
                persona, e
            );
            HostManagerError::BootstrapLinkFailed
        })?;

        // Register the child's channel with the router to handle cross-process communication.
        self.router.register_node(persona, child_tx_channel).await;

        // Spawn a background listener to asynchronously handle incoming messages from the child.
        let incoming_tx = self.router.get_incoming_tx();
        tokio::task::spawn_blocking(move || {
            while let Ok(packet) = parent_rx.recv() {
                if incoming_tx.blocking_send((persona, packet)).is_err() {
                    break;
                }
            }
            println!("[Main Process] Listener for {:?} terminated.", persona);
        });

        // Log the active child handle to ensure clean process termination scoping later.
        let mut workers = self.active_workers.lock().unwrap();
        workers.push(child);

        Ok(())
    }

    /// Provides access to the capability enforcer for validating process privileges.
    #[inline]
    pub fn enforcer(&self) -> &CentralizedCapabilityEnforcer {
        &self.enforcer
    }

    /// Provides access to the IPC router for cross-process communication.
    #[inline]
    pub fn router(&self) -> &FerrumIpcRouter {
        &self.router
    }
}

impl Drop for FerrumHostManager {
    /// Cleans up active child workers on destruction to ensure no orphan processes leak.
    fn drop(&mut self) {
        if let Ok(mut workers) = self.active_workers.lock() {
            for mut child in workers.drain(..) {
                let _ = child.kill();
            }
        }
    }
}

// Inside /crates/ferrum-helper/src/persona.rs

use ferrum_sandbox::{SandboxConfig, linux};
use ipc_channel::ipc::{IpcSender, IpcReceiver};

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
            linux::enforce_linux_namespaces(&config)
                .map_err(|_| "Failed to initialize Linux isolation namespaces")?;
        }

        // 2. Lock down the system call capability surface area via tight seccomp filters
        unsafe {
            linux::activate_seccomp_filter()
                .map_err(|_| "Failed to apply strict seccomp system-call filter barrier")?;
        }

        Ok(())
    }

    /// Connects back to the parent process over the bootstrap channel and enters the infinite message loop.
    pub fn run_event_loop(&self, bootstrap_channel_name: &str) -> Result<(), &'static str> {
        println!("[Worker {:?}] Initiating bootstrap handshake over token: {}", self, bootstrap_channel_name);

        // 1. Connect to the parent's one-shot bootstrap server socket
        let bootstrap_sender = IpcSender::<Vec<u8>>::connect(bootstrap_channel_name.to_string())
            .map_err(|_| "Failed to establish primitive connection over bootstrap uplink socket")?;

        // 2. Create the permanent bidirectional channel pair for runtime execution packets
        let (worker_tx, worker_rx): (IpcSender<Vec<u8>>, IpcReceiver<Vec<u8>>) = ipc_channel::ipc::channel()
            .map_err(|_| "Failed to allocate internal cross-process data channel pair")?;

        // 3. Serialize our local sender handle and fire it up through the bootstrap link to register with the parent router
        // ipc-channel allows sending raw Senders/Receivers across process lines transparently via OS file descriptor passing
        let serialized_handshake_payload = bincode::serialize(&worker_tx)
            .map_err(|_| "Failed to serialize worker channel sender payload descriptor")?;

        bootstrap_sender.send(serialized_handshake_payload)
            .map_err(|_| "Failed to dispatch channel registration handle packet to parent")?;

        println!("[Worker {:?}] Handshake completed successfully. Monitoring incoming packet loop...", self);

        // 4. Enter the infinite message polling event loop execution state
        loop {
            match worker_rx.recv() {
                Ok(raw_packet) => {
                    // Packet received safely across the kernel process boundary!
                    // In future updates, we pass this directly to our raw command routing tables.
                    if raw_packet.is_empty() {
                        continue;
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

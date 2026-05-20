// Inside /crates/ferrum-helper/src/persona.rs

use ferrum_sandbox::{SandboxConfig, linux};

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
            // The Renderer needs filesystem restrictions but no network
            WorkerPersona::Renderer => SandboxConfig::production_default(),
            // The GPU process is heavily confined; needs access to hardware sockets but no network or filesystem visibility
            WorkerPersona::Gpu => SandboxConfig {
                deny_network: true,
                isolate_pid: true,
                restrict_filesystem: true,
            },
            // The PluginHost isolates individual WebAssembly runtimes completely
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

    /// Executes the isolated, infinite worker runtime loop specific to this persona.
    pub fn run_event_loop(&self, bootstrap_channel_name: &str) -> Result<(), &'static str> {
        println!("[Worker] Persona {:?} active. Bootstrap channel locked: {}", self, bootstrap_channel_name);

        // In the next step, we will connect back to the parent and trade shared memory tokens.
        // For now, we seed the structural engine event runner.
        match self {
            WorkerPersona::Renderer => {
                // Future point: Initialize raw X11 / Wayland surface bridges
            }
            WorkerPersona::Gpu => {
                // Future point: Hook into vulcan/egl device instances
            }
            WorkerPersona::PluginHost => {
                // Future point: Spin up the Wasmtime compilation engine block
            }
        }

        Ok(())
    }
}

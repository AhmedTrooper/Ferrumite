// Inside /crates/ferrum-sandbox/src/macos.rs
use crate::{SandboxConfig, SandboxError};

pub unsafe fn enforce_macos_sandbox(_config: &SandboxConfig) -> Result<(), SandboxError> {
    // Stubs cleanly out for alternative compilation profiles
    Ok(())
}

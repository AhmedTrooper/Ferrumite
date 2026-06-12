// Inside /crates/ferrum-sandbox/src/macos.rs
use crate::{SandboxProfile, SandboxError};

pub unsafe fn enforce_macos_sandbox(_profile: SandboxProfile) -> Result<(), SandboxError> {
    // Stubs cleanly out for alternative compilation profiles
    Ok(())
}

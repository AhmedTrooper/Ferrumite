// Inside /crates/ferrum-sandbox/src/windows.rs
use crate::{SandboxProfile, SandboxError};

pub unsafe fn enforce_windows_sandbox(_profile: SandboxProfile) -> Result<(), SandboxError> {
    Ok(())
}

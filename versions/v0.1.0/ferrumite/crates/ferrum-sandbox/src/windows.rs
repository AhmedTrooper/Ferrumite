// Inside /crates/ferrum-sandbox/src/windows.rs
use crate::{SandboxConfig, SandboxError};

pub unsafe fn enforce_windows_sandbox(_config: &SandboxConfig) -> Result<(), SandboxError> {
    Ok(())
}

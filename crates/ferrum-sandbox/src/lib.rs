// Inside /crates/ferrum-sandbox/src/lib.rs

pub mod linux;
pub mod macos;
pub mod windows;

/// Universal error variants returned during process quarantine boundary enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxError {
    UnimplementedPlatform,
    NamespaceCreationFailed,
    SeccompFilterFailed,
    ChrootFailed,
    DropPrivilegesFailed,
}

/// Structural container configuration parameters governing the child execution context limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxConfig {
    pub deny_network: bool,
    pub isolate_pid: bool,
    pub restrict_filesystem: bool,
}

impl SandboxConfig {
    /// Returns an airtight, default-deny baseline configuration profile.
    pub const fn production_default() -> Self {
        Self {
            deny_network: true,
            isolate_pid: true,
            restrict_filesystem: true,
        }
    }
}

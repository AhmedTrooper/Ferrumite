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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxProfile {
    Renderer,
    Gpu,
    PluginBroker,
    PluginWorker,
}

pub fn apply_sandbox(profile: SandboxProfile) -> Result<(), SandboxError> {
    #[cfg(target_os = "linux")]
    {
        unsafe { linux::apply_linux_sandbox(profile) }
    }
    #[cfg(target_os = "macos")]
    {
        unsafe { macos::enforce_macos_sandbox(profile) }
    }
    #[cfg(target_os = "windows")]
    {
        unsafe { windows::enforce_windows_sandbox(profile) }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err(SandboxError::UnimplementedPlatform)
    }
}

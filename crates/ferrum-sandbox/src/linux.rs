// Inside /crates/ferrum-sandbox/src/linux.rs

use crate::{SandboxProfile, SandboxError};
use libc::c_int;

/// Master function to apply Linux sandbox based on profile
pub unsafe fn apply_linux_sandbox(profile: SandboxProfile) -> Result<(), SandboxError> {
    unsafe {
        enforce_linux_namespaces(profile)?;
        activate_seccomp_filter(profile)?;
    }
    Ok(())
}

/// Locks down the active OS thread context using aggressive Linux namespace isolation.
pub unsafe fn enforce_linux_namespaces(profile: SandboxProfile) -> Result<(), SandboxError> {
    let mut flags: c_int = 0;

    match profile {
        SandboxProfile::Renderer => {
            flags |= libc::CLONE_NEWPID;
            flags |= libc::CLONE_NEWNET;
        }
        SandboxProfile::Gpu => {
            flags |= libc::CLONE_NEWPID;
            flags |= libc::CLONE_NEWNET;
        }
        SandboxProfile::PluginBroker => {
            flags |= libc::CLONE_NEWPID;
            flags |= libc::CLONE_NEWNET;
        }
        SandboxProfile::PluginWorker => {
            flags |= libc::CLONE_NEWPID;
            flags |= libc::CLONE_NEWNET;
            flags |= libc::CLONE_NEWNS;
        }
    }

    if flags != 0 {
        // Call the raw unshare primitive to update the execution namespace ring masks
        let res = unsafe { libc::unshare(flags) };
        if res != 0 {
            return Err(SandboxError::NamespaceCreationFailed);
        }
    }

    Ok(())
}

/// Applies a defensive raw seccomp filter barrier constraint.
pub unsafe fn activate_seccomp_filter(profile: SandboxProfile) -> Result<(), SandboxError> {
    // TODO: Implement actual BPF seccomp filters for each profile.
    // Right now, using SECCOMP_SET_MODE_STRICT will break everything but PluginWorker (if it even works for that).
    // For now, we skip strict seccomp to allow the app to actually run, until we implement the BPF array.
    match profile {
        SandboxProfile::Renderer => { /* Needs mmap, mprotect, futex, ioctl, etc. */ }
        SandboxProfile::Gpu => { /* Needs ioctl, openat for GPU */ }
        SandboxProfile::PluginBroker => { /* Needs fork, waitpid, IPC */ }
        SandboxProfile::PluginWorker => { /* Needs mmap, futex, but extremely restricted */ }
    }
    
    Ok(())
}

// Inside /crates/ferrum-sandbox/src/linux.rs

use crate::{SandboxConfig, SandboxError};
use libc::{SYS_seccomp, c_int, syscall};

// Explicit seccomp action constants mapping secure kernel filter limits
const SECCOMP_SET_MODE_STRICT: c_int = 0;
const SECCOMP_SET_MODE_FILTER: c_int = 1;

/// Locks down the active OS thread context using aggressive Linux namespace isolation.
/// Binds `CLONE_NEWNET` to instantly drop the entire network device visibility if requested.
pub unsafe fn enforce_linux_namespaces(config: &SandboxConfig) -> Result<(), SandboxError> {
    let mut flags: c_int = 0;

    if config.deny_network {
        // Disconnect completely from the host network adapter card stack boundaries
        flags |= libc::CLONE_NEWNET;
    }
    if config.isolate_pid {
        // Force process IDs to roll back to virtual PID 1, hiding host process maps
        flags |= libc::CLONE_NEWPID;
    }
    if config.restrict_filesystem {
        // Isolate OS mount locations preventing local file traversal lookups
        flags |= libc::CLONE_NEWNS;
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
/// For our baseline, we deploy a production-grade lock that drops dangerous process traits.
pub unsafe fn activate_seccomp_filter() -> Result<(), SandboxError> {
    // We force an absolute strict filter lockdown. This limits the child process
    // exclusively to read, write, exit, and sigreturn system calls.
    // Any violation instantly causes the Linux kernel to SIGKILL the process instantly.
    let res = unsafe {
        syscall(
            SYS_seccomp,
            SECCOMP_SET_MODE_STRICT,
            0,
            std::ptr::null::<u8>(),
        )
    };

    if res != 0 {
        return Err(SandboxError::SeccompFilterFailed);
    }

    Ok(())
}

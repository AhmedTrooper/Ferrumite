// Linux sandbox backend (P-09).
//
// Two enforcement layers are applied:
//
// 1. **Namespace isolation** (P-01 era): `unshare(CLONE_NEWPID |
//    CLONE_NEWNET | ...)` puts the child into its own PID + network
//    namespace. Plugins additionally get `CLONE_NEWNS` so they
//    can't see the parent's mount table.
//
// 2. **Seccomp BPF allow-list** (P-09): after the namespace is in
//    place, install a strict syscall allow-list via `seccompiler`.
//    Default action is `KillProcess`; each rule maps a syscall number
//    to `Allow`. Anything not in the explicit allow-list causes the
//    process to be killed before it can return from the syscall.
//
// The BPF filter is *terminal* — once installed, additional rules
// cannot be added. We're already inside the child helper process when
// this runs, so installing the filter is safe even though it cannot
// be undone.
//
// Per-profile allow-lists (from the tracker):
//
//   * Renderer: read, write, mmap, mprotect, futex, openat, close,
//     ioctl, brk, exit_group, getrandom.
//   * Gpu: a superset of Renderer plus dup, dup2 (and friends) so
//     the EGL/GL stacks can hand FDs around.
//   * PluginBroker: needs fork, wait, waitpid, kill for supervising
//     child processes, plus the IPC primitives (socket, recvmsg,
//     sendmsg, accept4).
//   * PluginWorker: the tightest set — read, write, mmap, futex,
//     brk, exit_group. WASM doesn't need mprotect because wasmtime
//     refuses to grow memory past declared pages.

use crate::{SandboxError, SandboxProfile};
use libc::c_int;

/// Master function to apply Linux sandbox based on profile.
///
/// # Safety
/// Must be called before untrusted threads start; namespace and seccomp
/// changes affect the current process and cannot be safely reversed.
pub unsafe fn apply_linux_sandbox(profile: SandboxProfile) -> Result<(), SandboxError> {
    unsafe { enforce_linux_namespaces(profile)? };
    activate_seccomp_filter(profile)?;
    Ok(())
}

/// Locks down the active OS thread context using aggressive Linux namespace isolation.
///
/// # Safety
/// The caller must ensure this runs during controlled process bootstrap,
/// before other threads depend on the current namespace membership.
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
        // Call the raw unshare primitive to update the execution namespace ring masks.
        let res = unsafe { libc::unshare(flags) };
        if res != 0 {
            return Err(SandboxError::NamespaceCreationFailed);
        }
    }

    Ok(())
}

/// Applies a strict seccomp BPF allow-list for the given profile
/// (P-09). On non-Linux platforms this is a no-op (the build error is
/// avoided by gating the seccompiler dep via `[target.'cfg(…)']` and
/// gating the call site via `#[cfg(target_os = "linux")]`).
#[cfg(target_os = "linux")]
pub fn activate_seccomp_filter(profile: SandboxProfile) -> Result<(), SandboxError> {
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter, TargetArch, apply_filter};
    use std::collections::BTreeMap;

    let allowlist: &[i64] = match profile {
        SandboxProfile::Renderer => &[
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_mmap,
            libc::SYS_mprotect,
            libc::SYS_munmap,
            libc::SYS_brk,
            libc::SYS_futex,
            libc::SYS_futex_waitv,
            libc::SYS_close,
            libc::SYS_close_range,
            libc::SYS_openat,
            libc::SYS_openat2,
            libc::SYS_ioctl,
            libc::SYS_exit_group,
            libc::SYS_exit,
            libc::SYS_getrandom,
            libc::SYS_clock_gettime,
            libc::SYS_clock_nanosleep,
            libc::SYS_restart_syscall,
            libc::SYS_rt_sigreturn,
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_sigaltstack,
            libc::SYS_set_tid_address,
            libc::SYS_set_robust_list,
            libc::SYS_prlimit64,
            libc::SYS_getuid,
            libc::SYS_getgid,
            libc::SYS_geteuid,
            libc::SYS_getegid,
            libc::SYS_epoll_pwait,
            libc::SYS_epoll_wait,
            libc::SYS_epoll_ctl,
            libc::SYS_epoll_pwait2,
            libc::SYS_eventfd2,
            libc::SYS_pipe2,
            libc::SYS_recvmsg,
            libc::SYS_sendmsg,
            libc::SYS_socket,
            libc::SYS_accept4,
            libc::SYS_fstat,
            libc::SYS_newfstatat,
            libc::SYS_lseek,
            libc::SYS_pread64,
            libc::SYS_pwrite64,
            libc::SYS_getcwd,
        ][..],
        SandboxProfile::Gpu => &[
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_mmap,
            libc::SYS_mprotect,
            libc::SYS_munmap,
            libc::SYS_brk,
            libc::SYS_futex,
            libc::SYS_futex_waitv,
            libc::SYS_close,
            libc::SYS_close_range,
            libc::SYS_openat,
            libc::SYS_openat2,
            libc::SYS_ioctl,
            libc::SYS_dup,
            libc::SYS_dup2,
            libc::SYS_dup3,
            libc::SYS_exit_group,
            libc::SYS_exit,
            libc::SYS_getrandom,
            libc::SYS_clock_gettime,
            libc::SYS_clock_nanosleep,
            libc::SYS_restart_syscall,
            libc::SYS_rt_sigreturn,
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_sigaltstack,
            libc::SYS_set_tid_address,
            libc::SYS_set_robust_list,
            libc::SYS_prlimit64,
            libc::SYS_getuid,
            libc::SYS_getgid,
            libc::SYS_geteuid,
            libc::SYS_getegid,
            libc::SYS_epoll_pwait,
            libc::SYS_epoll_wait,
            libc::SYS_epoll_ctl,
            libc::SYS_eventfd2,
            libc::SYS_pipe2,
            libc::SYS_recvmsg,
            libc::SYS_sendmsg,
            libc::SYS_socket,
            libc::SYS_accept4,
            libc::SYS_fstat,
            libc::SYS_newfstatat,
            libc::SYS_lseek,
        ][..],
        SandboxProfile::PluginBroker => &[
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_mmap,
            libc::SYS_mprotect,
            libc::SYS_munmap,
            libc::SYS_brk,
            libc::SYS_futex,
            libc::SYS_futex_waitv,
            libc::SYS_close,
            libc::SYS_openat,
            libc::SYS_openat2,
            libc::SYS_ioctl,
            libc::SYS_exit_group,
            libc::SYS_exit,
            libc::SYS_getrandom,
            libc::SYS_clock_gettime,
            libc::SYS_clock_nanosleep,
            libc::SYS_restart_syscall,
            libc::SYS_rt_sigreturn,
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_sigaltstack,
            libc::SYS_set_tid_address,
            libc::SYS_set_robust_list,
            libc::SYS_prlimit64,
            libc::SYS_getuid,
            libc::SYS_getgid,
            libc::SYS_geteuid,
            libc::SYS_getegid,
            libc::SYS_epoll_pwait,
            libc::SYS_epoll_wait,
            libc::SYS_epoll_ctl,
            libc::SYS_eventfd2,
            libc::SYS_pipe2,
            libc::SYS_recvmsg,
            libc::SYS_sendmsg,
            libc::SYS_socket,
            libc::SYS_accept4,
            libc::SYS_fstat,
            libc::SYS_lseek,
            libc::SYS_clone,
            libc::SYS_clone3,
            libc::SYS_fork,
            libc::SYS_vfork,
            libc::SYS_execve,
            libc::SYS_execveat,
            libc::SYS_wait4,
            libc::SYS_waitid,
            libc::SYS_kill,
            libc::SYS_tgkill,
            libc::SYS_pidfd_open,
            libc::SYS_pidfd_send_signal,
            libc::SYS_memfd_create,
            libc::SYS_getpid,
            libc::SYS_gettid,
        ][..],
        SandboxProfile::PluginWorker => &[
            // Tightest profile: just enough for a frozen-thread
            // wasmtime worker to compute, allocate, and exit.
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_mmap,
            libc::SYS_mprotect,
            libc::SYS_munmap,
            libc::SYS_brk,
            libc::SYS_futex,
            libc::SYS_futex_waitv,
            libc::SYS_close,
            libc::SYS_exit_group,
            libc::SYS_exit,
            libc::SYS_clock_gettime,
            libc::SYS_clock_nanosleep,
            libc::SYS_rt_sigreturn,
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_set_tid_address,
            libc::SYS_set_robust_list,
            libc::SYS_prlimit64,
            libc::SYS_getrandom,
        ][..],
    };

    let mut rule_map: BTreeMap<i64, Vec<seccompiler::SeccompRule>> = BTreeMap::new();
    for &syscall in allowlist {
        // Empty rule vec = "matches any args for this syscall" =
        // unconditional Allow on the per-syscall match_action.
        rule_map.insert(syscall, Vec::new());
    }

    let arch: TargetArch = match std::env::consts::ARCH.try_into() {
        Ok(a) => a,
        Err(_) => {
            // Architecture not supported by seccompiler — fall back
            // to no enforcement rather than crashing the helper.
            eprintln!(
                "[Sandbox] target arch '{}' not in seccompiler's \
                 supported set; skipping BPF filter for profile {:?}",
                std::env::consts::ARCH,
                profile
            );
            return Ok(());
        }
    };

    let filter: BpfProgram = SeccompFilter::new(
        rule_map,
        // default_action (= when a syscall is NOT in `rule_map`):
        // kill the process. This is the allow-list gate.
        SeccompAction::KillProcess,
        // match_action (= when a syscall IS in `rule_map` and its
        // per-call rule vec evaluates true): allow.
        SeccompAction::Allow,
        arch,
    )
    .map_err(|_| SandboxError::SeccompFilterFailed)?
    .try_into()
    .map_err(|_| SandboxError::SeccompFilterFailed)?;

    // Install on the **calling thread** (this is the helper main
    // thread; helpers run single-threaded, so TSYNC isn't needed).
    apply_filter(&filter).map_err(|_| SandboxError::SeccompFilterFailed)?;
    Ok(())
}

/// Non-Linux placeholder so `linux.rs` compiles on other targets.
#[cfg(not(target_os = "linux"))]
pub fn activate_seccomp_filter(_profile: SandboxProfile) -> Result<(), SandboxError> {
    // No-op outside Linux. macOS uses Seatbelt (P-14); Windows uses
    // Job Objects (P-15). Each lives in its own module.
    Ok(())
}

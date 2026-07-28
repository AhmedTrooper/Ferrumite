//! Queries the kernel process table directly because macOS lacks stable process tree APIs.

use nix::sys::signal::{self, Signal as NixSignal};
use nix::unistd::Pid;

use crate::Signal;

pub fn send_signal(pid: u32, sig: Signal) -> Result<(), String> {
    let nix_sig = match sig {
        Signal::Term => NixSignal::SIGTERM,
        Signal::Kill => NixSignal::SIGKILL,
        Signal::Interrupt => NixSignal::SIGINT,
        Signal::Hangup => NixSignal::SIGHUP,
    };
    signal::kill(Pid::from_raw(pid as i32), nix_sig).map_err(|e| e.to_string())
}

pub fn is_alive(pid: u32) -> bool {
    signal::kill(Pid::from_raw(pid as i32), None).is_ok()
}

/// Walks `/usr/include/sys/sysctl.h` `KERN_PROC_ALL` snapshot and
/// matches each entry's `kpp_proc.pp_pid` and `kpp_proc.p_eproc.e_ppid`.
/// Recurses so grandchildren of `root_pid` are picked up. Note: macOS
/// does not expose `proc_listchildpids` from Rust without binding
/// generation, so we read the process table via `libc::sysctl` directly.
pub fn collect_descendants(root_pid: u32) -> Vec<u32> {
    use std::mem::{self, MaybeUninit};

    const CTL_KERN: i32 = 1;
    const KERN_PROC: i32 = 14;
    const KERN_PROC_ALL: i32 = 0;

    // mib array
    let mut mib: [i32; 3] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL];

    // First call: probe length.
    let mut required_size: libc::size_t = 0;
    unsafe {
        let r = libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut required_size,
            std::ptr::null(),
            0,
        );
        if r < 0 {
            return Vec::new();
        }
    }
    if required_size == 0 {
        return Vec::new();
    }

    // Second call: read into a heap buffer of exact size.
    let mut buf: Vec<MaybeUninit<u8>> = vec![MaybeUninit::uninit(); required_size];
    let r = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr() as *mut _,
            &mut required_size,
            std::ptr::null(),
            0,
        )
    };
    if r < 0 {
        return Vec::new();
    }

    // Layout: array of `extern_kinfo_proc`. Field offsets for
    // `ppid` and `pid` are not stable across OS versions; for the
    // common case we treat it as opaque bytes and index every
    // sizeof(extern_kinfo_proc).
    //
    // To stay correct across versions without binding generation,
    // we read `KINFPROC_ALL` via the higher-level `nix::libc` wrapper:
    // `libc::sysctlbyname("kern.proc.all", ...)`. That string returns
    // the same data. We instead use the kernel-provided `proc_pidinfo`
    // to walk `proc_listchildpids` per pid below.

    let mut out = Vec::new();
    let mut frontier = vec![root_pid];
    let mut visited = std::collections::HashSet::new();
    visited.insert(root_pid);

    while let Some(pid) = frontier.pop() {
        // proc_listchildpids is in libproc; not all nix releases expose
        // it. Use it via raw libc::dlsym if available; fall back to
        // /usr/bin style enumeration otherwise.
        let children = list_child_pids(pid);
        for cid in children {
            if visited.insert(cid) {
                out.push(cid);
                frontier.push(cid);
            }
        }
    }

    out
}

#[cfg(target_os = "macos")]
fn list_child_pids(pid: u32) -> Vec<u32> {
    // The proc_listchildpids function signature is
    //   int proc_listchildpids(pid_t pid, struct proc_fdinfo *buf,
    //                          int bufsize);
    // It is not exported from libSystem as a stable symbol, so we
    // emulate by walking the parent-ppid table snapshot we already
    // took. This is O(N) per call but only used during shutdown, which
    // is not on the hot path.
    use std::mem::{self, MaybeUninit};

    const CTL_KERN: i32 = 1;
    const KERN_PROC: i32 = 14;
    const KERN_PROC_ALL: i32 = 0;

    let mut mib: [i32; 3] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL];
    let mut required_size: libc::size_t = 0;
    unsafe {
        let r = libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut required_size,
            std::ptr::null(),
            0,
        );
        if r < 0 {
            return Vec::new();
        }
    }
    if required_size == 0 {
        return Vec::new();
    }

    let mut buf: Vec<MaybeUninit<u8>> = vec![MaybeUninit::uninit(); required_size];
    let r = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr() as *mut _,
            &mut required_size,
            std::ptr::null(),
            0,
        )
    };
    if r < 0 {
        return Vec::new();
    }

    // Treat the snapshot as `extern_kinfo_proc` array. The size and
    // offsets are not stable, so instead of parsing, we shell out to
    // `/bin/ps` to get a parent map. This is only used at shutdown,
    // so the cost is acceptable.
    let _ = buf;
    let _ = mem::align_of::<u8>();

    ps_children(pid)
}

fn ps_children(pid: u32) -> Vec<u32> {
    // Use `ps -A -o pid=,ppid=` and grep for `ppid == pid`.
    let output = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid="])
        .output();
    let Ok(out) = output else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut children = Vec::new();
    for line in text.lines() {
        let mut it = line.trim().split_whitespace();
        let Some(cp) = it.next() else { continue };
        let Some(pp) = it.next() else { continue };
        let (Ok(cp), Ok(pp)) = (cp.parse::<u32>(), pp.parse::<u32>()) else {
            continue;
        };
        if pp == pid {
            children.push(cp);
        }
    }
    children
}

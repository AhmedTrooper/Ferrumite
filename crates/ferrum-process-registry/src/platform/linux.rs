//! Scrapes /proc instead of relying on process groups to reliably track and signal detached child processes.

use nix::sys::signal::{self, Signal as NixSignal};
use nix::unistd::Pid;
use procfs::ProcError;

use crate::Signal;

/// Best-effort: send `signal` to `pid`. Errors are returned as `String`
/// because the registry's `RegistryError::Signal` accepts one.
pub fn send_signal(pid: u32, sig: Signal) -> Result<(), String> {
    let nix_sig = match sig {
        Signal::Term => NixSignal::SIGTERM,
        Signal::Kill => NixSignal::SIGKILL,
        Signal::Interrupt => NixSignal::SIGINT,
        Signal::Hangup => NixSignal::SIGHUP,
    };
    signal::kill(Pid::from_raw(pid as i32), nix_sig).map_err(|e| e.to_string())
}

/// Returns `true` if `kill(pid, 0)` succeeds (process exists and we have
/// permission to signal it).
pub fn is_alive(pid: u32) -> bool {
    signal::kill(Pid::from_raw(pid as i32), None).is_ok()
}

/// Walks `/proc/<pid>/task/*/children` recursively and returns the
/// flattened descendant set (excluding the input pid itself). The result
/// is in BFS order so callers can signal leaves first by iterating
/// `.rev()`.
pub fn collect_descendants(root_pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut frontier = vec![root_pid];
    let mut visited = std::collections::HashSet::new();
    visited.insert(root_pid);

    while let Some(pid) = frontier.pop() {
        // Each thread can have its own children list (Linux quirk).
        // Read /proc/<pid>/task/<tid>/children for every tid.
        let Ok(proc) = procfs::process::Process::new(pid as i32) else {
            continue;
        };
        let Ok(threads) = proc.tasks() else { continue };
        for t in threads {
            // Each `Task` from `tasks()` is itself a `ProcResult`.
            let Ok(task) = t else { continue };
            // `Task::children()` returns `ProcResult<Vec<u32>>`.
            let Ok(children) = task.children() else {
                continue;
            };
            for cid in children {
                if visited.insert(cid) {
                    out.push(cid);
                    frontier.push(cid);
                }
            }
        }
    }

    out
}

#[allow(dead_code)]
fn _silence_procfs_error() -> Result<(), ProcError> {
    Ok(())
}

//! Lifecycle state machine for a tracked process.

use serde::{Deserialize, Serialize};

/// Status of a single tracked process. Transitions:
/// `Spawning → Running → (Exited | Killed | Failed)`. Once in a
/// terminal state the entry is kept around until `prune()` reclaims it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProcessStatus {
    /// `tokio::process::Command::spawn` returned; `pid` is captured but
    /// the process has not yet moved off the kernel's runnable queue.
    Spawning { pid: u32 },
    /// Process is alive and the supervisor has confirmed `wait()` is
    /// not yet returning.
    Running { pid: u32 },
    /// Process exited on its own with the given exit code (or `None` if
    /// terminated by a signal).
    Exited(Option<i32>),
    /// Killed by an explicit registry call (`kill` or `kill_tree`) —
    /// either via `SIGTERM`/`SIGKILL` on Unix or `TerminateProcess` on
    /// Windows.
    Killed { signal: String },
    /// Spawn failed or the supervisor panicked/errored. Carries a
    /// short message suitable for surfacing in logs and JS.
    Failed(String),
}

impl ProcessStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            ProcessStatus::Exited(_) | ProcessStatus::Killed { .. } | ProcessStatus::Failed(_)
        )
    }

    pub fn pid(&self) -> Option<u32> {
        match self {
            ProcessStatus::Spawning { pid }
            | ProcessStatus::Running { pid } => Some(*pid),
            _ => None,
        }
    }
}

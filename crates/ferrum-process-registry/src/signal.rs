//! Cross-platform signal enum. Mapped to per-OS primitives in
//! `crate::platform`.

use serde::{Deserialize, Serialize};

/// Portable signal identifier. On Windows `Kill` maps to
/// `TerminateProcess` and `Term` maps to a console-close event when
/// available; otherwise to `TerminateProcess` as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    /// Graceful — Unix `SIGTERM`, Windows console close.
    Term,
    /// Forceful — Unix `SIGKILL`, Windows `TerminateProcess`.
    Kill,
    /// Unix-only — `SIGINT` (Ctrl-C).
    #[cfg_attr(target_os = "windows", serde(skip))]
    Interrupt,
    /// Unix-only — hangup.
    #[cfg_attr(target_os = "windows", serde(skip))]
    Hangup,
}

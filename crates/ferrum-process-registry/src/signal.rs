//! Defines a unified signal enum to abstract OS-specific process termination semantics.

use serde::{Deserialize, Serialize};

/// Normalizes termination signals across platforms to ensure consistent lifecycle management of spawned processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    /// Triggers a graceful shutdown to allow processes to flush state and exit cleanly.
    Term,
    /// Forcibly halts the process to handle unresponsive or fatally hung states.
    Kill,
    /// Emulates a keyboard interrupt to stop interactive tasks safely (Unix only).
    #[cfg_attr(target_os = "windows", serde(skip))]
    Interrupt,
    /// Notifies daemons of terminal detachment to trigger reloads or safe termination (Unix only).
    #[cfg_attr(target_os = "windows", serde(skip))]
    Hangup,
}

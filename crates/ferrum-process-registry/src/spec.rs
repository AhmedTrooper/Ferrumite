//! `SpawnSpec` and its building blocks.
//!
//! The user describes what they want to spawn; the registry translates
//! it into a `tokio::process::Command`, attaches supervision, and
//! registers the result.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ProcessId;

/// Which input/output stream mode to apply per stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StdioMode {
    /// Detached — `/dev/null`.
    Null,
    /// Inherit from this process.
    Inherit,
    /// Capture into the registry's ring buffer; subscribe via
    /// `on_stdout` / `on_stderr` listeners.
    Pipe,
    /// Internal-use default (currently identical to `Null`).
    Buffer,
    /// Caller has configured stdio themselves via an out-of-band
    /// mechanism (e.g. a custom `tokio::process::Command::stdout`
    /// before spawning). The registry does not touch the streams.
    Raw,
    /// Raw byte chunks delivered via `on_stdout_chunk` /
    /// `on_stderr_chunk` instead of line-buffered `on_stdout` /
    /// `on_stderr`. Use for high-volume or non-text streams where
    /// line buffering is wrong (binary protocols, large logs, anything
    /// piped straight to a file viewer).
    Chunk,
}

/// Identifies what an entry's `parent` is, so closing the parent can
/// optionally cascade-kill the subtree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParentRef {
    /// No parent — the registry root. Will survive `shutdown_all` only
    /// if explicitly listed.
    None,
    /// The host app process (Main).
    App,
    /// A specific window; closing that window may cascade-kill this
    /// process if `kill_on_parent_exit: true`.
    Window { label: String },
    /// Another tracked process. The chain may extend arbitrarily deep.
    Process { id: ProcessId },
}

impl ParentRef {
    pub(crate) fn process_id(&self) -> Option<ProcessId> {
        match self {
            ParentRef::Process { id } => Some(*id),
            _ => None,
        }
    }
}

/// User-facing description of a process to spawn. Serialized directly so
/// it can ride the IPC wire from JS straight into the registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnSpec {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default = "default_parent")]
    pub parent: ParentRef,
    #[serde(default = "default_stdin")]
    pub stdin_mode: StdioMode,
    #[serde(default = "default_stdout")]
    pub stdout_mode: StdioMode,
    #[serde(default = "default_stderr")]
    pub stderr_mode: StdioMode,
    /// If `true`, the registry cascades `kill_tree` when the `parent` is
    /// destroyed; if `false`, the registry only tracks it.
    #[serde(default)]
    pub kill_on_parent_exit: bool,
    /// Tokio's `Command::kill_on_drop` — kills the process when the
    /// owning tokio handle is dropped. Independent of registry cascade.
    #[serde(default)]
    pub kill_on_drop: bool,
    /// Bounded ring buffer size (lines) for stdout/stderr capture when
    /// `stdout_mode == Pipe` or `stderr_mode == Pipe`. Default 1024.
    #[serde(default = "default_capture")]
    pub capture_stdout_buffer: usize,
    /// Optional user-friendly label, surfaced in `list()` for debugging.
    #[serde(default)]
    pub label: Option<String>,
}

fn default_parent() -> ParentRef {
    ParentRef::App
}
fn default_stdin() -> StdioMode {
    StdioMode::Null
}
fn default_stdout() -> StdioMode {
    StdioMode::Pipe
}
fn default_stderr() -> StdioMode {
    StdioMode::Pipe
}
fn default_capture() -> usize {
    1024
}

impl Default for SpawnSpec {
    fn default() -> Self {
        Self {
            program: String::new(),
            args: Vec::new(),
            env: HashMap::new(),
            cwd: None,
            parent: default_parent(),
            stdin_mode: default_stdin(),
            stdout_mode: default_stdout(),
            stderr_mode: default_stderr(),
            kill_on_parent_exit: false,
            kill_on_drop: false,
            capture_stdout_buffer: default_capture(),
            label: None,
        }
    }
}

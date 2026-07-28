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

/// Why a `SpawnSpec` was rejected by [`SpawnSpec::validate`]. Returned
/// as a structured error so the IPC layer can surface a precise message
/// back to the page (and so unit tests can match on the variant, not
/// a string).
///
/// P-27: every entry point that consumes a `SpawnSpec` (whether from
/// JS via `process:spawn` or from a future plugin worker) must call
/// `validate()` before reaching the registry. The variant set is
/// intentionally small — adding a new field shape to `SpawnSpec` is
/// the right time to add a new rejection variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnSpecError {
    /// `program` was empty or contained only whitespace. This is the
    /// most common mistake — JS sent `{}` or the field name was
    /// wrong (`command` vs `program`).
    EmptyProgram,
    /// `capture_stdout_buffer` was set to 0. The registry uses this
    /// as the ring-buffer size; 0 would mean "never capture" but the
    /// field is meant to size a buffer that is *meant to capture*.
    /// If the user wants no capture, they should pick `Null` stdio.
    InvalidCaptureBuffer,
}

impl std::fmt::Display for SpawnSpecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnSpecError::EmptyProgram => {
                write!(
                    f,
                    "SpawnSpec.program is empty; provide the path or name of the executable to run"
                )
            }
            SpawnSpecError::InvalidCaptureBuffer => write!(
                f,
                "SpawnSpec.capture_stdout_buffer must be > 0 when stdio mode is Pipe; \
                 use StdioMode::Null if you want no capture"
            ),
        }
    }
}

impl std::error::Error for SpawnSpecError {}

impl SpawnSpec {
    /// Reject shapes that would crash the registry or produce a
    /// nonsensical spawn. This is the **only** validation gate: any
    /// handler that accepts a `SpawnSpec` from a less-trusted source
    /// (the JS shim, a plugin worker, etc.) must call this before
    /// handing the spec to `ProcessRegistry::spawn`.
    ///
    /// The check is intentionally *fail-closed*: any new heuristic
    /// that would block a previously-allowed shape must be added as
    /// a new `SpawnSpecError` variant so the policy stays auditable.
    ///
    /// P-27 security rationale: the `process:spawn` capability is the
    /// most dangerous one in the catalogue. An empty `program` would
    /// either error inside `tokio::process::Command::spawn` (varying
    /// by OS — `ENOENT` on Linux, an opaque error on Windows) or, worse,
    /// succeed when the OS PATH contains a `.` lookup quirk. Validating
    /// here gives us one stable error path that the JS shim can match
    /// on.
    pub fn validate(&self) -> Result<(), SpawnSpecError> {
        if self.program.trim().is_empty() {
            return Err(SpawnSpecError::EmptyProgram);
        }
        if self.capture_stdout_buffer == 0 {
            return Err(SpawnSpecError::InvalidCaptureBuffer);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_accepts_well_formed_spec() {
        let spec = SpawnSpec {
            program: "/usr/bin/echo".to_string(),
            ..SpawnSpec::default()
        };
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn validate_rejects_empty_program() {
        let spec = SpawnSpec::default();
        assert_eq!(spec.validate(), Err(SpawnSpecError::EmptyProgram));
    }

    #[test]
    fn validate_rejects_whitespace_only_program() {
        let spec = SpawnSpec {
            program: "   \t\n".to_string(),
            ..SpawnSpec::default()
        };
        assert_eq!(spec.validate(), Err(SpawnSpecError::EmptyProgram));
    }

    #[test]
    fn validate_rejects_zero_capture_buffer() {
        let spec = SpawnSpec {
            program: "/bin/true".to_string(),
            capture_stdout_buffer: 0,
            ..SpawnSpec::default()
        };
        assert_eq!(spec.validate(), Err(SpawnSpecError::InvalidCaptureBuffer));
    }

    #[test]
    fn validate_is_fail_closed_on_explicit_empty_program() {
        // JS explicitly sent an empty `program`. This is the
        // realistic edge case (some user code computes the program
        // string dynamically and forgot to populate it). Unlike a
        // missing field — which serde rejects before us with
        // "missing field `program`" — an empty string survives
        // deserialization and must be caught here.
        let json = serde_json::json!({ "program": "", "args": ["-la"] });
        let spec: SpawnSpec =
            serde_json::from_value(json).expect("deserialises with explicit empty program");
        assert_eq!(spec.program, "");
        assert_eq!(spec.validate(), Err(SpawnSpecError::EmptyProgram));
    }

    #[test]
    fn missing_program_field_fails_at_serde_layer() {
        // The opposite direction: a JSON object that omits
        // `program` entirely must fail at deserialization, before
        // we ever call `validate()`. This documents the layered
        // defence so future refactors know both layers exist.
        let json = serde_json::json!({ "args": ["-la"] });
        let res: Result<SpawnSpec, _> = serde_json::from_value(json);
        assert!(res.is_err(), "serde must reject missing required field");
    }

    #[test]
    fn error_messages_are_actionable() {
        // Both display impls must name what the user did wrong.
        let empty = SpawnSpecError::EmptyProgram.to_string();
        assert!(empty.contains("program"), "msg: {empty}");
        let cap = SpawnSpecError::InvalidCaptureBuffer.to_string();
        assert!(cap.contains("capture_stdout_buffer"), "msg: {cap}");
    }
}

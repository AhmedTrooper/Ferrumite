//! Isolates individual process state to prevent the global registry from becoming a monolithic bottleneck.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::spec::{ParentRef, StdioMode};
use crate::status::ProcessStatus;

/// Opaque, globally-unique identifier. Distinct from the kernel `pid`,
/// which can be recycled after a process exits.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
    Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ProcessId(pub Uuid);

impl ProcessId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ProcessId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for ProcessId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// One buffered line from the supervised process's stdout or stderr.
/// `is_stderr` distinguishes output channels when the ring is read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessStdoutLine {
    pub line: String,
    pub is_stderr: bool,
    pub timestamp_ms: i64,
}

/// Per-process metadata surfaced in `list()` and `get()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessMetadata {
    pub program: String,
    pub args: Vec<String>,
    pub label: Option<String>,
    pub parent: ParentRef,
    pub started_at_ms: i64,
}

/// Internal entry stored in the registry's `by_id` map. Cheap to clone:
/// the ring buffer caps at `capture_stdout_buffer` lines (default 1024).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessEntry {
    pub id: ProcessId,
    pub pid: u32,
    pub status: ProcessStatus,
    pub metadata: ProcessMetadata,
    pub kill_on_parent_exit: bool,
    /// Bounded ring for captured stdout/stderr.
    pub stdout_ring: VecDeque<ProcessStdoutLine>,
    stdout_capacity: usize,
    /// Per-stream mode selected at spawn. The supervisor reads these
    /// in `supervise` to decide between `pump_stdout` (line-buffered)
    /// and `pump_stdout_chunked` (raw bytes).
    pub stdout_mode: StdioMode,
    pub stderr_mode: StdioMode,
    /// Cumulative byte offset for `StdioMode::Chunk` consumers.
    /// Tracked separately from `stdout_ring` because chunked streams
    /// don't push lines.
    pub stdout_chunk_offset: u64,
    pub stderr_chunk_offset: u64,
}

impl ProcessEntry {
    pub(crate) fn new(
        id: ProcessId,
        pid: u32,
        program: String,
        args: Vec<String>,
        label: Option<String>,
        parent: ParentRef,
        kill_on_parent_exit: bool,
        capture_buffer: usize,
        stdout_mode: StdioMode,
        stderr_mode: StdioMode,
    ) -> Self {
        Self {
            id,
            pid,
            status: ProcessStatus::Spawning { pid },
            metadata: ProcessMetadata {
                program,
                args,
                label,
                parent,
                started_at_ms: now_ms(),
            },
            kill_on_parent_exit,
            stdout_ring: VecDeque::with_capacity(capture_buffer),
            stdout_capacity: capture_buffer,
            stdout_mode,
            stderr_mode,
            stdout_chunk_offset: 0,
            stderr_chunk_offset: 0,
        }
    }

    pub(crate) fn push_stdout(&mut self, line: String, is_stderr: bool) {
        if self.stdout_ring.len() >= self.stdout_capacity {
            self.stdout_ring.pop_front();
        }
        self.stdout_ring.push_back(ProcessStdoutLine {
            line,
            is_stderr,
            timestamp_ms: now_ms(),
        });
    }
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

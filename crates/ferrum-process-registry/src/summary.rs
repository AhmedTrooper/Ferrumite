//! Lightweight summary returned by `ProcessRegistry::list()`.

use serde::{Deserialize, Serialize};

use crate::entry::{ProcessEntry, ProcessId};
use crate::status::ProcessStatus;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessSummary {
    pub id: ProcessId,
    pub pid: u32,
    pub program: String,
    pub args: Vec<String>,
    pub label: Option<String>,
    pub status: ProcessStatus,
    pub started_at_ms: i64,
}

impl ProcessSummary {
    pub(crate) fn from_entry(entry: &ProcessEntry) -> Self {
        Self {
            id: entry.id,
            pid: entry.pid,
            program: entry.metadata.program.clone(),
            args: entry.metadata.args.clone(),
            label: entry.metadata.label.clone(),
            status: entry.status.clone(),
            started_at_ms: entry.metadata.started_at_ms,
        }
    }
}

//! Listener trait implementations receive lifecycle and stream events.
//!
//! The trait is intentionally small and uses `&self` receivers with
//! `Arc<dyn ProcessListener>` storage so multiple subscribers (the JS
//! bridge, a UI dashboard, a logger) can coexist.

use async_trait::async_trait;

use crate::entry::ProcessId;
use crate::status::ProcessStatus;

/// Sink for registry events. Subscribe by calling
/// `ProcessRegistry::register_listener`.
#[async_trait]
pub trait ProcessListener: Send + Sync + 'static {
    /// Fires once per status transition (`Spawning → Running → …`).
    fn on_status_changed(&self, id: ProcessId, status: ProcessStatus) {
        let _ = (id, status);
    }
    /// Fires when a child exits on its own.
    fn on_exited(
        &self,
        id: ProcessId,
        exit_code: Option<i32>,
        signal: Option<String>,
    ) {
        let _ = (id, exit_code, signal);
    }
    /// Fires when the registry cannot supervise the process any more
    /// (spawn error, supervisor panic, etc.).
    fn on_failed(&self, id: ProcessId, message: String) {
        let _ = (id, message);
    }
    /// Fires for each stdout line captured by the supervisor. May be
    /// high-volume — implementers are expected to be cheap.
    async fn on_stdout(&self, id: ProcessId, line: String) {
        let _ = (id, line);
    }
    /// Fires for each stderr line captured by the supervisor.
    async fn on_stderr(&self, id: ProcessId, line: String) {
        let _ = (id, line);
    }
}

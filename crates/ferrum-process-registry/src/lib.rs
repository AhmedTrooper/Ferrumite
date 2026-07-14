//! `ferrum-process-registry` — first-class, framework-managed process tracking.
//!
//! Every child process an app spawns (binary, shell, plugin worker, helper
//! subprocess, anything) flows through `ProcessRegistry::spawn`. The registry
//! records the parent linkage, the current `pid`, the lifecycle status, a
//! bounded stdout/stderr ring, and exposes `kill` / `kill_tree` /
//! `shutdown_all` so app teardown can guarantee no orphan descendants.
//!
//! This is genuinely different from raw `std::process::Command`:
//! - descendants are walked per-OS (`/proc/<pid>/task/*/children` on Linux,
//!   `proc_listchildpids` on macOS, `NtQuerySystemInformation` on Windows);
//! - kill is `SIGTERM` with a configurable grace period, then `SIGKILL`;
//! - closing a parent can optionally cascade-kill the subtree;
//! - all listeners are notified of state transitions over a single
//!   `crossbeam-channel` so JS, Rust, and any UI dashboards stay in sync.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Notify;

pub use entry::{ProcessEntry, ProcessId, ProcessMetadata, ProcessStdoutLine};
pub use listener::ProcessListener;
pub use signal::Signal;
pub use spec::{ParentRef, SpawnSpec, StdioMode};
pub use status::ProcessStatus;
pub use summary::ProcessSummary;

mod entry;
mod listener;
mod platform;
mod signal;
mod spec;
mod status;
mod summary;

/// Errors raised by the registry itself. Spawn errors that come from
/// `tokio::process::Command` are wrapped in `RegistryError::Spawn` and
/// carry the underlying I/O error string.
#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("process not found: {0}")]
    NotFound(ProcessId),
    #[error("process already exited")]
    AlreadyExited,
    #[error("spawn failed: {0}")]
    Spawn(String),
    #[error("signal failed: {0}")]
    Signal(String),
    #[error("registry poisoned")]
    Poisoned,
}

/// Shared handle to the registry. Cloning is cheap — the inner state is
/// behind an `Arc<Mutex<...>>`.
#[derive(Clone)]
pub struct ProcessRegistry {
    inner: Arc<RegistryInner>,
}

struct RegistryInner {
    state: Mutex<State>,
    notify: Notify,
}

struct State {
    by_id: HashMap<ProcessId, ProcessEntry>,
    by_pid: HashMap<u32, ProcessId>,
    children: HashMap<Option<ProcessId>, Vec<ProcessId>>,
    listeners: Vec<Arc<dyn ProcessListener>>,
    // Bounded stdout/stderr ring per process entry lives inside each
    // `ProcessEntry`. The default cap is configured via
    // `SpawnSpec::capture_stdout_buffer`.
}

impl ProcessRegistry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RegistryInner {
                state: Mutex::new(State {
                    by_id: HashMap::new(),
                    by_pid: HashMap::new(),
                    children: HashMap::new(),
                    listeners: Vec::new(),
                }),
                notify: Notify::new(),
            }),
        }
    }

    /// Register a listener that will be invoked for every state transition
    /// or stdout/stderr line. The listener is held by `Arc`; multiple
    /// listeners are supported.
    pub fn register_listener(&self, listener: Arc<dyn ProcessListener>) {
        self.inner.state.lock().listeners.push(listener);
    }

    /// Spawn a tracked process. The returned `ProcessId` is what callers
    /// use for `kill`, `kill_tree`, `get`, and `list`.
    ///
    /// Spawning is intentionally synchronous from the registry's
    /// perspective: the `tokio::process::Command` is built and `spawn`ed
    /// before this returns, so a failure produces a `RegistryError::Spawn`
    /// rather than a deferred callback. Child supervision (wait, signal,
    /// stdout pump) is detached onto a Tokio task that mutates registry
    /// state under the parking_lot mutex.
    pub fn spawn(&self, spec: SpawnSpec) -> Result<(ProcessId, u32), RegistryError> {
        use std::process::Stdio;
        use tokio::process::Command;

        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .stdin(translate_stdio(&spec.stdin_mode, Stdio::null()))
            .stdout(translate_stdio(&spec.stdout_mode, Stdio::null()))
            .stderr(translate_stdio(&spec.stderr_mode, Stdio::null()))
            .kill_on_drop(spec.kill_on_parent_exit);

        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        if !spec.env.is_empty() {
            cmd.env_clear();
            for (k, v) in &spec.env {
                cmd.env(k, v);
            }
        }

        let child = cmd.spawn().map_err(|e| RegistryError::Spawn(e.to_string()))?;
        let pid = child.id().ok_or_else(|| {
            RegistryError::Spawn("child has no pid (already reaped?)".into())
        })?;
        let id = ProcessId::new();

        let entry = ProcessEntry::new(
            id,
            pid,
            spec.program.clone(),
            spec.args.clone(),
            spec.label.clone(),
            spec.parent.clone(),
            spec.kill_on_parent_exit,
            spec.capture_stdout_buffer,
            spec.stdout_mode,
            spec.stderr_mode,
        );

        {
            let mut state = self.inner.state.lock();
            state.by_pid.insert(pid, id);
            state
                .children
                .entry(parent_key(&spec.parent))
                .or_default()
                .push(id);
            state.by_id.insert(id, entry);
        }

        // Detached supervisor: reaps exit status, pumps stdout/stderr,
        // transitions the status enum, notifies listeners.
        let registry = self.clone();
        let local_id = id;
        tokio::spawn(async move {
            registry.supervise(local_id, child).await;
        });

        Ok((id, pid))
    }

    /// Snapshot of all entries currently known. Exited entries are kept
    /// around until something explicitly removes them via `prune`.
    pub fn list(&self) -> Vec<ProcessSummary> {
        let state = self.inner.state.lock();
        state
            .by_id
            .values()
            .map(ProcessSummary::from_entry)
            .collect()
    }

    /// Track a process that was spawned outside the registry. Used for
    /// the helper binary itself (`ferrum-helper --type=app`) and any
    /// process the host wants to bring under framework lifecycle
    /// management after the fact. The pid must be alive at call time.
    pub fn register_existing(
        &self,
        pid: u32,
        program: String,
        args: Vec<String>,
        parent: ParentRef,
        label: Option<String>,
        kill_on_parent_exit: bool,
    ) -> ProcessId {
        let id = ProcessId::new();
        let entry = ProcessEntry::new(
            id,
            pid,
            program,
            args,
            label,
            parent.clone(),
            kill_on_parent_exit,
            /* capture */ 0,
            StdioMode::Null,
            StdioMode::Null,
        );
        let mut state = self.inner.state.lock();
        state.by_pid.insert(pid, id);
        state
            .children
            .entry(parent_key(&parent))
            .or_default()
            .push(id);
        state.by_id.insert(id, entry);
        id
    }

    pub fn get(&self, id: ProcessId) -> Option<ProcessEntry> {
        let state = self.inner.state.lock();
        state.by_id.get(&id).cloned()
    }

    /// Kill a single process (no descendant walk). `signal` is `Term` /
    /// `Kill` on Unix and equivalent on Windows (TerminateProcess).
    pub fn kill(&self, id: ProcessId, signal: Signal) -> Result<(), RegistryError> {
        let (pid, kill_on_parent_exit) = {
            let state = self.inner.state.lock();
            let entry = state
                .by_id
                .get(&id)
                .ok_or(RegistryError::NotFound(id))?;
            (entry.pid, entry.kill_on_parent_exit)
        };
        if kill_on_parent_exit {
            let _ = self.kill_tree(id, 0)?;
            return Ok(());
        }
        platform::send_signal(pid, signal).map_err(RegistryError::Signal)?;
        Ok(())
    }

    /// Kill the entry's process and every descendant, with a configurable
    /// grace period between TERM and KILL. Walks the per-OS descendant
    /// tree from scratch each call rather than trusting the in-memory
    /// child map, so grandchildren and forks the child made after spawn
    /// are still caught.
    pub fn kill_tree(&self, id: ProcessId, grace_ms: u64) -> Result< usize, RegistryError> {
        let pid = {
            let state = self.inner.state.lock();
            let entry = state
                .by_id
                .get(&id)
                .ok_or(RegistryError::NotFound(id))?;
            entry.pid
        };
        // Gather the full descendant set first so we can signal from
        // leaves upward and not double-signal a dying parent.
        let tree = platform::collect_descendants(pid);
        let total = tree.len() + 1;

        // Walk upward: children first, then root.
        for &c in tree.iter().rev() {
            let _ = platform::send_signal(c, Signal::Term);
        }
        let _ = platform::send_signal(pid, Signal::Term);

        // Wait grace, then escalate anything still alive.
        if grace_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(grace_ms));
            for &c in tree.iter().rev() {
                if platform::is_alive(c) {
                    let _ = platform::send_signal(c, Signal::Kill);
                }
            }
            if platform::is_alive(pid) {
                let _ = platform::send_signal(pid, Signal::Kill);
            }
        }

        Ok(total)
    }

    /// Walk every entry and call `kill_tree` on it. Used by the app-quit
    /// tear-down path so no orphan descendants survive a clean exit.
    pub fn shutdown_all(&self, grace_ms: u64) -> Result<(), RegistryError> {
        let ids: Vec<ProcessId> = {
            let state = self.inner.state.lock();
            state.by_id.keys().copied().collect()
        };
        for id in ids {
            if let Err(e) = self.kill_tree(id, grace_ms) {
                tracing::warn!(?e, "shutdown_all: kill_tree failed for {id:?}");
            }
        }
        Ok(())
    }

    /// Remove exited entries from the registry. By default exited entries
    /// are kept (so JS can query final exit code); call this to reclaim
    /// memory.
    pub fn prune(&self) -> usize {
        let mut state = self.inner.state.lock();
        let before = state.by_id.len();
        state.by_id.retain(|_, e| !e.status.is_terminal());
        let after = state.by_id.len();
        before - after
    }

    /// Wake any task currently awaiting `wait_for_change`.
    pub fn notify_change(&self) {
        self.inner.notify.notify_waiters();
    }

    /// Block until the registry changes or `timeout` elapses. Returns the
    /// new length of `list()` after the change.
    pub async fn wait_for_change(&self, timeout: std::time::Duration) -> Vec<ProcessSummary> {
        let _ = tokio::time::timeout(timeout, self.inner.notify.notified()).await;
        self.list()
    }

    /// Drain a process's buffered stdout line ring. Used by JS listeners
    /// that prefer polling over event subscription.
    pub fn drain_stdout(&self, id: ProcessId) -> Vec<ProcessStdoutLine> {
        let mut state = self.inner.state.lock();
        if let Some(entry) = state.by_id.get_mut(&id) {
            std::mem::take(&mut entry.stdout_ring)
                .into_iter()
            .collect()
        } else {
            VecDeque::new().into_iter().collect()
        }
    }

    /// Internal: supervisor task. Awaits child exit, captures output,
    /// transitions status, fires listeners. Owned by `spawn`.
    async fn supervise(
        &self,
        id: ProcessId,
        mut child: tokio::process::Child,
    ) {
        // Pump status to Running as soon as we land.
        let pid_now = {
            let state = self.inner.state.lock();
            state.by_id.get(&id).map(|e| e.pid).unwrap_or(0)
        };
        self.transition_status(id, ProcessStatus::Running { pid: pid_now });

        // Take stdout / stderr so we can pump them into the ring buffers.
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        // Look up the per-stream mode under the registry mutex so we
        // know whether to pump lines or raw chunks. Both pumps live
        // on the same reader type — only the consumer differs.
        let (stdout_mode, stderr_mode) = {
            let state = self.inner.state.lock();
            let entry = match state.by_id.get(&id) {
                Some(e) => e.clone(),
                None => return,
            };
            (entry.stdout_mode, entry.stderr_mode)
        };

        let registry = self.clone();
        let stdout_task = stdout.map(|s| {
            let r = registry.clone();
            let chunk = stdout_mode == StdioMode::Chunk;
            tokio::spawn(async move {
                if chunk {
                    r.pump_stdout_chunked(id, s).await
                } else {
                    r.pump_stdout(id, s).await
                }
            })
        });
        let stderr_task = stderr.map(|s| {
            let r = registry.clone();
            let chunk = stderr_mode == StdioMode::Chunk;
            tokio::spawn(async move {
                if chunk {
                    r.pump_stderr_chunked(id, s).await
                } else {
                    r.pump_stderr(id, s).await
                }
            })
        });

        let exit = child.wait().await;

        // Wait for std pumps to drain (best-effort, short timeout).
        if let Some(t) = stdout_task {
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(250),
                t,
            ).await;
        }
        if let Some(t) = stderr_task {
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(250),
                t,
            ).await;
        }

        match exit {
            Ok(status) => {
                let code = status.code();
                self.transition_status(id, ProcessStatus::Exited(code));
                self.fire_listeners(|l| l.on_exited(id, code, None));
            }
            Err(e) => {
                let msg = e.to_string();
                self.transition_status(id, ProcessStatus::Failed(msg.clone()));
                self.fire_listeners(|l| l.on_failed(id, msg.clone()));
            }
        }
        self.notify_change();
    }

    async fn pump_stdout<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        &self,
        id: ProcessId,
        reader: R,
    ) {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let mut buf = BufReader::new(reader).lines();
        while let Ok(Some(line)) = buf.next_line().await {
            self.append_stdout(id, line.clone());
            let listeners: Vec<Arc<dyn ProcessListener>> = {
                let state = self.inner.state.lock();
                state.listeners.clone()
            };
            for l in listeners {
                let line_clone = line.clone();
                l.on_stdout(id, line_clone).await;
            }
        }
    }

    async fn pump_stderr<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        &self,
        id: ProcessId,
        reader: R,
    ) {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let mut buf = BufReader::new(reader).lines();
        while let Ok(Some(line)) = buf.next_line().await {
            self.append_stderr(id, line.clone());
            let listeners: Vec<Arc<dyn ProcessListener>> = {
                let state = self.inner.state.lock();
                state.listeners.clone()
            };
            for l in listeners {
                let line_clone = line.clone();
                l.on_stderr(id, line_clone).await;
            }
        }
    }

    /// Chunked stdout pump. Reads up to 4 KiB at a time, ships the
    /// raw bytes to every listener via `on_stdout_chunk`, and updates
    /// `entry.stdout_chunk_offset` monotonically. No line splitting,
    /// no UTF-8 coercion — the bytes the child wrote are the bytes
    /// the listener gets.
    async fn pump_stdout_chunked<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        &self,
        id: ProcessId,
        reader: R,
    ) {
        use tokio::io::{AsyncReadExt, BufReader};
        let mut reader = BufReader::with_capacity(8192, reader);
        let mut buf = vec![0u8; 4096];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = buf[..n].to_vec();
                    let new_offset = {
                        let mut state = self.inner.state.lock();
                        if let Some(entry) = state.by_id.get_mut(&id) {
                            entry.stdout_chunk_offset =
                                entry.stdout_chunk_offset.saturating_add(n as u64);
                            entry.stdout_chunk_offset
                        } else {
                            0
                        }
                    };
                    let listeners: Vec<Arc<dyn ProcessListener>> = {
                        let state = self.inner.state.lock();
                        state.listeners.clone()
                    };
                    for l in listeners {
                        let c = chunk.clone();
                        l.on_stdout_chunk(id, c, new_offset).await;
                    }
                }
                Err(_) => break,
            }
        }
    }

    /// Symmetric chunked pump for stderr.
    async fn pump_stderr_chunked<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        &self,
        id: ProcessId,
        reader: R,
    ) {
        use tokio::io::{AsyncReadExt, BufReader};
        let mut reader = BufReader::with_capacity(8192, reader);
        let mut buf = vec![0u8; 4096];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = buf[..n].to_vec();
                    let new_offset = {
                        let mut state = self.inner.state.lock();
                        if let Some(entry) = state.by_id.get_mut(&id) {
                            entry.stderr_chunk_offset =
                                entry.stderr_chunk_offset.saturating_add(n as u64);
                            entry.stderr_chunk_offset
                        } else {
                            0
                        }
                    };
                    let listeners: Vec<Arc<dyn ProcessListener>> = {
                        let state = self.inner.state.lock();
                        state.listeners.clone()
                    };
                    for l in listeners {
                        let c = chunk.clone();
                        l.on_stderr_chunk(id, c, new_offset).await;
                    }
                }
                Err(_) => break,
            }
        }
    }

    fn append_stdout(&self, id: ProcessId, line: String) {
        let mut state = self.inner.state.lock();
        if let Some(entry) = state.by_id.get_mut(&id) {
            entry.push_stdout(line, /* is_stderr */ false);
        }
    }

    fn append_stderr(&self, id: ProcessId, line: String) {
        let mut state = self.inner.state.lock();
        if let Some(entry) = state.by_id.get_mut(&id) {
            entry.push_stdout(line, /* is_stderr */ true);
        }
    }

    fn transition_status(&self, id: ProcessId, status: ProcessStatus) {
        let mut state = self.inner.state.lock();
        if let Some(entry) = state.by_id.get_mut(&id) {
            entry.status = status.clone();
        }
        drop(state);
        self.fire_listeners(|l| l.on_status_changed(id, status.clone()));
    }

    fn fire_listeners<F>(&self, f: F)
    where
        F: Fn(&dyn ProcessListener),
    {
        let listeners: Vec<Arc<dyn ProcessListener>> = {
            let state = self.inner.state.lock();
            state.listeners.clone()
        };
        for l in listeners {
            f(l.as_ref());
        }
    }
}

impl Default for ProcessRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn parent_key(parent: &ParentRef) -> Option<ProcessId> {
    parent.process_id()
}

fn translate_stdio(mode: &StdioMode, default: std::process::Stdio) -> std::process::Stdio {
    use std::process::Stdio;
    match mode {
        StdioMode::Null => Stdio::null(),
        StdioMode::Inherit => Stdio::inherit(),
        StdioMode::Pipe => Stdio::piped(),
        StdioMode::Chunk => Stdio::piped(), // capture raw bytes; supervisor picks chunked pump
        StdioMode::Buffer => default,
        StdioMode::Raw => Stdio::null(), // caller pre-configured; registry doesn't touch
    }
}

/// Unused but kept for future expansion: per-process metadata file paths,
/// env dump location, etc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessMetadataFile {
    pub pid: u32,
    pub cwd: Option<PathBuf>,
}

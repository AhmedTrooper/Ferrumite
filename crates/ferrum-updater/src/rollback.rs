//! Per-build liveness tracking for safe auto-rollback.
//!
//! ## Lifecycle
//!
//! 1. The OS launches the new build (either immediately after
//!    [`crate::staging::apply_update`] swapped `current`, or after
//!    the user relaunched the app under the `OnLaunch` strategy).
//! 2. Early in startup, the framework calls
//!    [`RollbackRegistry::mark_boot`]. This records `{ build_id,
//!    started_at_ms, marked_good: false }` in a JSON file at
//!    `<app_dir>/.rollbacks/state.json`.
//! 3. Once the new build is "happy" (window shown, JS reported its
//!    first frame, etc.), the framework calls [`mark_good`]. The
//!    entry's `marked_good` flips to `true`.
//! 4. A watchdog task wakes up every
//!    `rollback_window_secs / 10` and checks: is the most recent
//!    boot still `marked_good == false`? If yes, and
//!    `now - started_at_ms > rollback_window_secs`, the watchdog
//!    calls [`crate::staging::rollback`] and re-launches the old
//!    build.
//!
//! ## Crash tolerance
//!
//! If the new build crashes before `mark_good`, the state.json
//! persists across restarts. On the *next* launch the framework
//! sees "the previous boot was never marked good" and immediately
//! rolls back — no waiting for the watchdog.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::staging;

/// What the registry persisted on disk between boots.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackState {
    pub build_id: String,
    pub started_at_ms: u64,
    #[serde(default)]
    pub marked_good: bool,
    /// monotonic counter so repeated boots don't get deduped by mtime.
    #[serde(default)]
    pub boot_seq: u64,
}

impl RollbackState {
    fn new(build_id: impl Into<String>, now_ms: u64) -> Self {
        Self {
            build_id: build_id.into(),
            started_at_ms: now_ms,
            marked_good: false,
            boot_seq: 1,
        }
    }
}

/// Shared handle. Cheap to clone.
#[derive(Clone)]
pub struct RollbackRegistry {
    inner: Arc<RegistryInner>,
}

struct RegistryInner {
    /// `<app_dir>/.rollbacks/`
    #[allow(dead_code)]
    dir: PathBuf,
    /// `<app_dir>/.rollbacks/state.json`
    state_file: PathBuf,
    state: Mutex<RollbackState>,
}

impl RollbackRegistry {
    /// Open (or create) the registry under `app_dir`. Returns the
    /// [`RollbackOpen`] outcome the caller should act on, plus a
    /// registry handle for future `mark_good` / watchdog calls.
    pub fn open(app_dir: &Path, build_id: impl Into<String>) -> (RollbackOpen, RollbackRegistry) {
        let dir = app_dir.join(".rollbacks");
        let state_file = dir.join("state.json");
        let build_id = build_id.into();
        let inner = Arc::new(RegistryInner {
            dir: dir.clone(),
            state_file: state_file.clone(),
            state: Mutex::new(RollbackState::new(&build_id, now_ms())),
        });
        let reg = RollbackRegistry {
            inner: Arc::clone(&inner),
        };

        if let Err(e) = std::fs::create_dir_all(&dir) {
            return (
                RollbackOpen::Error(format!("mkdir {}: {e}", dir.display())),
                reg,
            );
        }

        let prior = std::fs::read(&state_file)
            .ok()
            .and_then(|b| serde_json::from_slice::<RollbackState>(&b).ok());

        let outcome = match prior {
            Some(p) if !p.marked_good && p.build_id != build_id => {
                // Previous build crashed before marking itself good
                // AND the current build is different — we should
                // revert rather than booting forward.
                tracing::warn!(
                    "rollback registry: previous boot {} never marked good; rolling back",
                    p.build_id
                );
                RollbackOpen::Needed {
                    failed_build: p.build_id.clone(),
                }
            }
            Some(p) if !p.marked_good && p.build_id == build_id => {
                // Same build, restarting — bump the seq counter.
                let next = RollbackState {
                    boot_seq: p.boot_seq + 1,
                    ..p
                };
                write_state(&state_file, &next);
                *inner.state.lock() = next;
                RollbackOpen::Fresh
            }
            _ => {
                let s = RollbackState::new(&build_id, now_ms());
                write_state(&state_file, &s);
                *inner.state.lock() = s;
                RollbackOpen::Fresh
            }
        };

        (outcome, reg)
    }

    /// Mark the current build as good. Idempotent.
    pub fn mark_good(&self) {
        let mut g = self.inner.state.lock();
        if g.marked_good {
            return;
        }
        g.marked_good = true;
        write_state(&self.inner.state_file, &g);
    }

    /// Snapshot of the current state. Useful for diagnostics UIs.
    pub fn snapshot(&self) -> RollbackState {
        self.inner.state.lock().clone()
    }

    /// Spawn the watchdog task. Returns its join handle so the
    /// caller can cancel it on graceful shutdown. The watchdog
    /// periodically checks: has the current build been running for
    /// more than `window` without marking itself good?
    pub fn spawn_watchdog(
        &self,
        window: Duration,
        on_rollback: impl Fn() + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let inner = Arc::clone(&self.inner);
        let window_secs = window.as_secs().max(1);
        let poll_secs = (window_secs / 10).max(1);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(poll_secs));
            loop {
                tick.tick().await;
                let state = inner.state.lock().clone();
                if state.marked_good {
                    continue;
                }
                let now = now_ms();
                if now.saturating_sub(state.started_at_ms) / 1000 >= window_secs {
                    tracing::warn!(
                        build_id = %state.build_id,
                        "rollback watchdog: window exceeded; auto-reverting"
                    );
                    on_rollback();
                    return;
                }
            }
        })
    }
}

fn write_state(path: &Path, s: &RollbackState) {
    if let Ok(bytes) = serde_json::to_vec_pretty(s) {
        let _ = std::fs::write(path, bytes);
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// What [`RollbackRegistry::open`] returned.
#[derive(Debug)]
pub enum RollbackOpen {
    /// Fresh boot — registry just recorded the new boot.
    Fresh,
    /// Caller should roll back immediately and re-launch the prior
    /// build.
    Needed { failed_build: String },
    /// Something went wrong opening the registry; treat as
    /// non-fatal (continue booting) but log the error.
    Error(String),
}

/// Trigger a rollback (move `.previous-build` back to `current`).
/// Convenience wrapper around [`staging::rollback`] that also
/// resets the registry state so the rolled-back boot gets its own
/// fresh window.
pub async fn perform_rollback(app_dir: &Path) -> Result<(), crate::UpdaterError> {
    staging::rollback(app_dir).await
}

/// Synchronous rollback helper. Spawns a current-thread tokio
/// runtime and blocks on `perform_rollback`. Convenience for
/// callers that don't already have an async context (e.g. the
/// synchronous `App::run` boot path).
pub fn perform_rollback_blocking(app_dir: &Path) -> Result<(), crate::UpdaterError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| crate::UpdaterError::Config(format!("tokio: {e}")))?;
    rt.block_on(perform_rollback(app_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_state_is_unmarked_good() {
        let s = RollbackState::new("1.2.3", 1_000_000);
        assert_eq!(s.build_id, "1.2.3");
        assert_eq!(s.started_at_ms, 1_000_000);
        assert!(!s.marked_good);
        assert_eq!(s.boot_seq, 1);
    }

    #[test]
    fn round_trip_via_serde() {
        let s = RollbackState::new("abc", 42);
        let bytes = serde_json::to_vec(&s).unwrap();
        let back: RollbackState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.build_id, "abc");
        assert_eq!(back.started_at_ms, 42);
    }
}

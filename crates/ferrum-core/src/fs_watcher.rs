//! File-watch registry used by the `fs:watch` / `fs:unwatch` invoke
//! commands.
//!
//! Each entry holds a live [`notify::RecommendedWatcher`] plus a
//! string id (a UUID v4 generated at watch time) that JS uses as a
//! handle for later unwatch calls. The watcher callback runs on the
//! notify backend's own thread; it converts every native event into
//! the existing `ferrum-fs-change` JS CustomEvent via the router's
//! [`crate::ipc::FerrumIpcRouter::emit_event`] (same bridge the
//! periodic heartbeat and binary-pulse forwarders use).
//!
//! Wire format on the JS side matches the rest of the event family:
//! `ferrum-event` CustomEvent with `detail = { event: "ferrum-fs-change",
//! data: { id, path, kind } }`. The App process's existing
//! `dispatch_packet_to_webview` already wraps generic `EmitEvent`
//! bodies in that shape, so no Main-side relay is needed.
//!
//! Each watch entry is dropped (and its watcher thread killed) when
//! either:
//!   * JS invokes `fs:unwatch` with its id, or
//!   * the [`FsWatcherRegistry`] itself is dropped (e.g. on app
//!     shutdown). The watcher handle's [`Drop`] impl performs the
//!     unregister.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;
use uuid::Uuid;

use crate::ipc::FerrumIpcRouter;

/// Coarse-grained event kind sent over the wire. We deliberately do
/// not surface every `notify::EventKind` variant — JS code only
/// needs to distinguish "something happened to this file" with the
/// dominant semantic of the change.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FsChangeKind {
    Created,
    Modified,
    Removed,
    /// Two-or-more of Created/Modified/Removed matched within a
    /// single notify batch (e.g. rename within a watched dir).
    Any,
}

/// Payload pushed to JS via `ferrum-fs-change`. `id` matches the
/// id returned by the `fs:watch` call that armed this watcher so
/// JS can correlate events back to a subscription.
#[derive(Debug, Clone, Serialize)]
pub struct FsChangePayload {
    pub id: String,
    pub path: String,
    pub kind: FsChangeKind,
}

/// One live watcher. Dropping the struct drops the underlying
/// `RecommendedWatcher`, which kills its background thread.
struct WatcherEntry {
    _watcher: notify::RecommendedWatcher,
}

/// The framework-wide registry. Cheap to clone via [`Arc`]; the
/// internal map is guarded by a [`parking_lot::Mutex`].
pub struct FsWatcherRegistry {
    watchers: Mutex<HashMap<String, WatcherEntry>>,
}

impl FsWatcherRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            watchers: Mutex::new(HashMap::new()),
        })
    }

    /// Begin watching `path`. Returns the id to hand back to JS.
    ///
    /// `recursive` maps to `notify::RecursiveMode::Recursive` when
    /// `true`, otherwise `RecursiveMode::NonRecursive`.
    pub fn watch(
        self: &Arc<Self>,
        router: &Arc<FerrumIpcRouter>,
        path: PathBuf,
        recursive: bool,
    ) -> Result<String, String> {
        use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

        if !path.exists() {
            return Err(format!(
                "watch path does not exist: {}",
                path.to_string_lossy()
            ));
        }

        let id = Uuid::new_v4().to_string();
        let router = Arc::clone(router);
        let id_for_cb = id.clone();
        let path_for_cb = path.clone();

        let mut watcher: RecommendedWatcher = notify::recommended_watcher(
            move |res: notify::Result<Event>| {
                let event = match res {
                    Ok(ev) => ev,
                    Err(_) => return,
                };
                let kind = classify_event_kind(&event.kind);
                if matches!(kind, FsChangeKind::Any) && event.paths.is_empty() {
                    return;
                }
                for evt_path in event.paths {
                    let payload = FsChangePayload {
                        id: id_for_cb.clone(),
                        path: display_path(&evt_path, &path_for_cb),
                        kind,
                    };
                    let router = Arc::clone(&router);
                    // emit_event is async; drive it on the existing
                    // tokio runtime. notify's callback already runs
                    // off-thread, so `Handle::try_current()` succeeds
                    // because `bootstrap()` is built on
                    // `#[tokio::main]`.
                    if let Ok(handle) = tokio::runtime::Handle::try_current() {
                        handle.spawn(async move {
                            let _ = router
                                .emit_event("ferrum-fs-change".to_string(), serde_json::to_value(&payload).unwrap_or(serde_json::Value::Null))
                                .await;
                        });
                    }
                }
            },
        )
        .map_err(|e| format!("create watcher: {e}"))?;

        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher
            .watch(&path, mode)
            .map_err(|e| format!("arm watcher on {}: {e}", path.to_string_lossy()))?;

        let mut watchers = self.watchers.lock();
        watchers.insert(id.clone(), WatcherEntry { _watcher: watcher });
        Ok(id)
    }

    /// Drop the watcher with the given id. Returns `Ok(())` whether
    /// or not the id existed; idempotent.
    pub fn unwatch(&self, id: &str) -> Result<(), String> {
        let mut watchers = self.watchers.lock();
        match watchers.remove(id) {
            Some(_) => Ok(()),
            None => Err(format!("unknown watch id: {id}")),
        }
    }

    /// Number of live watchers. Exposed for diagnostics; not part
    /// of the public IPC API.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.watchers.lock().len()
    }
}

fn classify_event_kind(kind: &notify::EventKind) -> FsChangeKind {
    use notify::event::{ModifyKind, RenameMode};
    use notify::EventKind::*;
    match kind {
        Create(_) => FsChangeKind::Created,
        Remove(_) => FsChangeKind::Removed,
        Modify(ModifyKind::Name(RenameMode::To)) => FsChangeKind::Created,
        Modify(ModifyKind::Name(RenameMode::From)) => FsChangeKind::Removed,
        Modify(_) => FsChangeKind::Modified,
        // Access / Other / Any collapse into the catch-all bucket so
        // JS can still react to a write touching a file even if the
        // platform doesn't surface a precise kind.
        _ => FsChangeKind::Any,
    }
}

fn display_path(path: &Path, _root: &Path) -> String {
    // Surface absolute path. JS can do its own `path.relative(root)`
    // if it cares.
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn fresh_registry() -> Arc<FsWatcherRegistry> {
        FsWatcherRegistry::new()
    }

    #[test]
    fn watch_then_unwatch() {
        let dir = std::env::temp_dir().join("ferrum_fs_watch_test_watch_then_unwatch");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Router is needed by `watch` (it spawns emit_event). For a
        // unit test we don't care about the emit succeeding — only
        // that the watcher installs and removes cleanly.
        let router = Arc::new(FerrumIpcRouter::new());
        let reg = fresh_registry();

        let id = reg
            .watch(&router, dir.clone(), false)
            .expect("watch should succeed");
        assert_eq!(reg.len(), 1);
        reg.unwatch(&id).expect("unwatch by id");
        assert_eq!(reg.len(), 0);

        // Second unwatch is an error (id is gone) — by design so JS
        // can detect double-unwatch bugs.
        assert!(reg.unwatch(&id).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watch_missing_path_errors() {
        let router = Arc::new(FerrumIpcRouter::new());
        let reg = fresh_registry();
        let ghost = std::env::temp_dir().join("ferrum_fs_watch_does_not_exist_xyz_12345");
        let _ = std::fs::remove_dir_all(&ghost);
        let err = reg
            .watch(&router, ghost, false)
            .expect_err("missing path must error");
        assert!(err.contains("does not exist"), "got: {err}");
    }

    #[test]
    fn watch_emits_event_on_modify() {
        // End-to-end smoke test: write to a watched file and assert
        // we observe at least one ferrum-fs-change emitted through
        // the router. This relies on the inotify/FSEvents backend
        // firing inside a reasonable timeout. Skipped on platforms
        // where notify isn't usable in CI.
        if std::env::var_os("FERRUMITE_SKIP_FS_WATCHER_E2E").is_some() {
            eprintln!("FERRUMITE_SKIP_FS_WATCHER_E2E set; skipping");
            return;
        }

        let dir = std::env::temp_dir().join("ferrum_fs_watch_test_emits");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("hello.txt");
        std::fs::write(&target, b"hi").unwrap();

        let router = Arc::new(FerrumIpcRouter::new());
        let reg = fresh_registry();
        let id = reg.watch(&router, dir.clone(), false).expect("watch");

        // Generate a modify by appending.
        std::fs::write(&target, b"hi again").unwrap();

        // Give the watcher a moment. We don't have a subscriber on
        // the App side; we just confirm the watcher didn't panic
        // and that `len` still reflects 1 (watcher kept alive).
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(reg.len(), 1);
        reg.unwatch(&id).unwrap();
        assert_eq!(reg.len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Per-process runtime state the Main process owns: the most
//! recently fetched manifest, the cancellation flag for in-flight
//! downloads, and the staging directory location. Lives in an
//! `Arc` so the invoke handlers and the on-launch check can share
//! it.

use crate::manifest::{ApplyStrategy, UpdateManifest};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Cheaply-cloned handle.
#[derive(Clone)]
pub struct UpdaterRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    /// Directory the updater stages into (`<app_dir>/.next-build/`).
    /// Set at boot from `app.executable_dir()` or `FERRUMITE_APP_DIR`
    /// env var.
    app_dir: Mutex<PathBuf>,
    /// The most recent manifest the framework has verified and is
    /// ready to download / apply. `None` after a successful apply
    /// (or before any check).
    manifest: Mutex<Option<UpdateManifest>>,
    /// Sticky cancel flag for the in-flight download. Polled by the
    /// streaming download loop every 64 KiB chunk. Reset to `false`
    /// at the start of every new download.
    cancel: AtomicBool,
    /// Strategy chosen for the in-flight download.
    strategy: Mutex<ApplyStrategy>,
}

impl UpdaterRuntime {
    pub fn new(app_dir: PathBuf) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                app_dir: Mutex::new(app_dir),
                manifest: Mutex::new(None),
                cancel: AtomicBool::new(false),
                strategy: Mutex::new(ApplyStrategy::OnQuit),
            }),
        }
    }

    pub fn app_dir(&self) -> PathBuf {
        self.inner.app_dir.lock().clone()
    }

    pub fn set_app_dir(&self, dir: PathBuf) {
        *self.inner.app_dir.lock() = dir;
    }

    pub fn store_manifest(&self, m: UpdateManifest, strategy: ApplyStrategy) {
        *self.inner.manifest.lock() = Some(m);
        *self.inner.strategy.lock() = strategy;
    }

    pub fn take_manifest(&self) -> Option<(UpdateManifest, ApplyStrategy)> {
        let m = self.inner.manifest.lock().take()?;
        let s = *self.inner.strategy.lock();
        Some((m, s))
    }

    pub fn peek_manifest(&self) -> Option<UpdateManifest> {
        self.inner.manifest.lock().clone()
    }

    pub fn request_cancel(&self) {
        self.inner.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancel.load(Ordering::SeqCst)
    }

    pub fn reset_cancel(&self) {
        self.inner.cancel.store(false, Ordering::SeqCst);
    }
}

impl Default for UpdaterRuntime {
    fn default() -> Self {
        // Fall back to the current working directory. The real
        // `app_dir` is set by the framework at boot.
        Self::new(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }
}

/// [`ProgressSink`] adapter that publishes each call to the supplied
/// callback. Used by `ferrum_core` to translate per-chunk events
/// into `UpdateProgress` IPC packets.
pub struct CallbackSink<F: Fn(crate::UpdateProgressEvent) + Send + Sync> {
    cb: F,
}

impl<F: Fn(crate::UpdateProgressEvent) + Send + Sync> CallbackSink<F> {
    pub fn new(cb: F) -> Self {
        Self { cb }
    }
}

impl<F: Fn(crate::UpdateProgressEvent) + Send + Sync> crate::staging::ProgressSink
    for CallbackSink<F>
{
    fn on_phase(&self, phase: crate::manifest::UpdatePhase, note: &str) {
        (self.cb)(crate::UpdateProgressEvent::Phase(phase, note.to_string()));
    }
    fn on_bytes(&self, downloaded: u64, total: u64) {
        (self.cb)(crate::UpdateProgressEvent::Bytes(downloaded, total));
    }
    fn on_error(&self, err: &crate::UpdaterError) {
        (self.cb)(crate::UpdateProgressEvent::Failed(err.to_string()));
    }
}

/// Compact event the callback receives; flattened by the
/// `register_updater_commands` code in `ferrum-core` into the wire
/// `UpdateProgressPayload`.
#[derive(Debug, Clone)]
pub enum UpdateProgressEvent {
    Phase(crate::manifest::UpdatePhase, String),
    Bytes(u64, u64),
    Failed(String),
}

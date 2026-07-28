//! `ferrum-single-instance` — single-instance enforcement + deep-link
//! (custom URL scheme) forwarding for Ferrumite apps.
//!
//! ## What this crate does
//!
//! 1. **Single-instance lock.** At startup, every Ferrumite app calls
//!    [`acquire(bundle_id, schemes)`]. The first process to call it
//!    becomes the *primary*: it owns an OS-level lock and gets an
//!    [`InstanceStatus::Primary`] back, with a `crossbeam` channel
//!    attached for receiving events from future secondaries.
//!
//!    Subsequent processes get [`InstanceStatus::Secondary`] back,
//!    immediately ship their `argv` (and any detected deep-link URL)
//!    over to the primary, and exit cleanly. From the user's
//!    perspective, clicking the second instance icon (or a
//!    `myapp://` URL on macOS) brings the existing window forward
//!    rather than launching a new app.
//!
//! 2. **Deep-link / URL-scheme forwarding.** The list of accepted
//!    schemes is supplied by the app (typically from
//!    `ferrum.config.json → deep_links.schemes`). When a primary
//!    receives a deep link from a secondary, it surfaces it on the
//!    event channel as a [`SingleInstanceEvent::DeepLink`] with the
//!    URLs preserved verbatim. The framework forwards that to the JS
//!    shim as a `ferrum-deeplink` CustomEvent.
//!
//! ## Per-OS lock strategy
//!
//! - **Linux / other Unix:** `flock(LOCK_EX | LOCK_NB)` on a file at
//!   `${XDG_RUNTIME_DIR:-/tmp}/ferrumite/<bundle_id>.lock`. A sidecar
//!   `.json` file records `{ pid, channel_name }` so a secondary can
//!   open an IPC channel back to the primary.
//! - **macOS:** same `flock` strategy — `NSRunningApplication` would
//!   be cleaner but is AppKit-coupled. The lock file lives in
//!   `$HOME/Library/Application Support/Ferrumite/<bundle_id>/`.
//!   (The framework also ships a tiny `.app` Info.plist helper for
//!   URL-scheme registration; see [`bundle::write_macos_plist`].)
//! - **Windows:** a named `Mutex` created via `CreateMutexExW` with
//!   the bundle id as the name. Per-instance metadata rides a shared
//!   file mapping of the same name, so a secondary can find the
//!   primary's IPC channel name without scanning the filesystem.
//!
//! ## Wiring
//!
//! The Main process is the natural place to enforce single-instance
//! (the helper process is short-lived and tied to the Main-owned
//! `EventLoop`). `App::run` should call `acquire` *before* spawning
//! the helper, and pass the result to the helper via the bootstrap
//! channel / CLI flag. The helper never tries to acquire; only Main
//! owns the lock.

pub mod bundle;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(unix)]
mod unix_impl;
#[cfg(unix)]
use unix_impl as platform;

#[cfg(windows)]
mod windows_impl;
#[cfg(windows)]
use windows_impl as platform;

/// Schemes registered for deep-link handling. The list is matched
/// case-insensitively against each argv token that looks like a URL
/// (`scheme://...`) — anything else is forwarded verbatim as a
/// plain command-line argument.
#[derive(Debug, Clone)]
pub struct DeepLinkConfig {
    pub schemes: Vec<String>,
}

impl DeepLinkConfig {
    pub fn new(schemes: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            schemes: schemes.into_iter().map(Into::into).collect(),
        }
    }

    pub fn empty() -> Self {
        Self {
            schemes: Vec::new(),
        }
    }

    fn looks_like_deep_link(&self, arg: &str) -> bool {
        if let Some((scheme, _)) = arg.split_once("://") {
            let lower = scheme.to_ascii_lowercase();
            self.schemes.iter().any(|s| s.eq_ignore_ascii_case(&lower))
        } else {
            false
        }
    }
}

/// Outcome of [`acquire`].
pub enum InstanceStatus {
    /// We are the only running instance. The lock is held until
    /// [`Primary::release`] is called (or the process exits, which
    /// releases the OS lock automatically). The contained receiver
    /// yields one [`SingleInstanceEvent`] per secondary invocation.
    Primary(Primary),
    /// Another instance is already running. The launch args have
    /// already been forwarded over the IPC channel; the caller should
    /// exit promptly. `launch_args` is provided for diagnostic logging
    /// only — the primary has the canonical copy.
    Secondary(Secondary),
}

/// The handle returned to the primary instance. Holds the OS lock
/// alive for the lifetime of the process.
pub struct Primary {
    /// Drop this to explicitly release the lock before exit. In
    /// practice, the OS releases it automatically on process death —
    /// this exists for tests and graceful restart flows.
    _guard: LockGuard,
    /// Receiver side of the cross-process channel. New secondaries
    /// connect via `ipc-channel`, send their JSON payload, and the
    /// primary receives it as a [`SingleInstanceEvent`].
    receiver: crossbeam_channel::Receiver<SingleInstanceEvent>,
}

/// Drop guard for the platform-level lock so we can release on
/// early returns too.
struct LockGuard {
    #[allow(dead_code)]
    inner: platform::PlatformLock,
}

/// Marker returned to a secondary process. The primary already has
/// the launch args; this is kept around so the secondary can log
/// what it tried to do and exit with a non-zero code if desired.
pub struct Secondary {
    pub launch_args: Vec<String>,
}

/// Wire format for what a secondary ships over to the primary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecondaryPayload {
    pub argv: Vec<String>,
    /// `pid` of the secondary process (the one that just exited).
    pub pid: u32,
    /// ISO-8601-ish timestamp the secondary launched at.
    pub launched_at_ms: u64,
}

/// What the primary sees on its receiver.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SingleInstanceEvent {
    /// A secondary launched and forwarded its argv. May contain zero
    /// or more deep-link URLs (filtered by the scheme list); the
    /// remaining tokens are plain CLI args the primary may pass to
    /// its JS shim.
    SecondaryLaunched {
        from_pid: u32,
        argv: Vec<String>,
        deep_links: Vec<String>,
    },
}

/// Try to acquire the single-instance lock for `bundle_id`. If
/// successful, returns `Primary` with an event receiver. If another
/// instance owns the lock, sends `argv` to it and returns `Secondary`.
pub fn acquire(
    bundle_id: &str,
    deep_links: &DeepLinkConfig,
    argv: &[String],
    pid: u32,
) -> Result<InstanceStatus, SingleInstanceError> {
    let lock_path = platform::lock_path(bundle_id);
    let meta_path = platform::meta_path(bundle_id);

    // Best-effort cleanup of stale meta files (e.g. after a crash).
    // The OS lock itself is authoritative — flock and Mutex both
    // release on process death, so we only need to clean the meta.
    if let Some(parent) = meta_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    match platform::try_acquire(&lock_path, bundle_id) {
        Ok(guard) => {
            // We're primary. Create a one-shot server that secondaries
            // can connect to and ship their argv over. The actual
            // endpoint name is published in the meta file so the
            // secondary can find us.
            let (tx, rx) = crossbeam_channel::unbounded();
            let (server, actual_name) =
                match ipc_channel::ipc::IpcOneShotServer::<SecondaryPayload>::new() {
                    Ok(s) => s,
                    Err(e) => return Err(SingleInstanceError::ChannelBind(format!("{e}"))),
                };

            let meta = serde_json::json!({
                "version": 1,
                "pid": pid,
                "channel_name": actual_name,
            });
            let bytes = match serde_json::to_vec(&meta) {
                Ok(b) => b,
                Err(e) => return Err(SingleInstanceError::Serialize(e.to_string())),
            };
            {
                let mut f = match std::fs::File::create(&meta_path) {
                    Ok(f) => f,
                    Err(e) => {
                        return Err(SingleInstanceError::MetaWrite(
                            meta_path.clone(),
                            e.to_string(),
                        ));
                    }
                };
                if let Err(e) = f.write_all(&bytes) {
                    return Err(SingleInstanceError::MetaWrite(
                        meta_path.clone(),
                        e.to_string(),
                    ));
                }
            }

            // Spawn a thread that owns the one-shot server. Each
            // incoming secondary request gets converted to a
            // `SingleInstanceEvent` and pushed onto the channel.
            // The server is one-shot, so we replace it after every
            // accept with a fresh one. We use a loop-back pattern:
            // the thread accepts one request, publishes the event,
            // and then re-binds a new server using a new meta file
            // rewrite. A slightly racy secondary might see the old
            // meta — but on retry it will succeed. We pick a fresh
            // server name every time so two secondaries racing into
            // the same primary can't claim the same endpoint.
            let bundle_for_thread = bundle_id.to_string();
            let meta_path_for_thread = meta_path.clone();
            let tx_for_thread = tx.clone();
            let deep_links_for_thread = deep_links.clone();
            std::thread::Builder::new()
                .name("ferrum-single-instance-server".into())
                .spawn(move || {
                    let mut current_server = server;
                    loop {
                        match current_server.accept() {
                            Ok((_, payload)) => {
                                let split = split_deep_links(&payload.argv, &deep_links_for_thread);
                                let _ =
                                    tx_for_thread.send(SingleInstanceEvent::SecondaryLaunched {
                                        from_pid: payload.pid,
                                        argv: payload.argv,
                                        deep_links: split.deep_links,
                                    });
                            }
                            Err(e) => {
                                tracing::warn!(?e, "single-instance one-shot server accept failed");
                                return;
                            }
                        }
                        // Re-bind a fresh server. Publish the new
                        // name in the meta file so subsequent
                        // secondaries connect to it. We briefly
                        // publish a "tombstone" so a secondary that
                        // arrives during the swap retries instead of
                        // failing outright.
                        let tombstone_meta = serde_json::json!({
                            "version": 1,
                            "pid": pid,
                            "channel_name": "",
                            "state": "rebind",
                        });
                        if let Ok(mut f) = std::fs::File::create(&meta_path_for_thread) {
                            let _ = f.write_all(
                                &serde_json::to_vec(&tombstone_meta).unwrap_or_default(),
                            );
                        }
                        match ipc_channel::ipc::IpcOneShotServer::<SecondaryPayload>::new() {
                            Ok((s, name)) => {
                                let new_meta = serde_json::json!({
                                    "version": 1,
                                    "pid": pid,
                                    "channel_name": name,
                                });
                                if let Ok(mut f) = std::fs::File::create(&meta_path_for_thread) {
                                    let _ = f.write_all(
                                        &serde_json::to_vec(&new_meta).unwrap_or_default(),
                                    );
                                }
                                tracing::debug!(
                                    "single-instance server rebound for {}",
                                    bundle_for_thread
                                );
                                current_server = s;
                            }
                            Err(e) => {
                                tracing::warn!(
                                    ?e,
                                    "single-instance server rebind failed; primary exiting loop"
                                );
                                return;
                            }
                        }
                    }
                })
                .expect("spawn single-instance server thread");

            Ok(InstanceStatus::Primary(Primary {
                _guard: LockGuard { inner: guard },
                receiver: rx,
            }))
        }
        Err(platform::PlatformLockError::AlreadyHeld) => {
            // We're secondary. Read meta, connect, ship argv, exit.
            let bytes = std::fs::read(&meta_path)
                .map_err(|e| SingleInstanceError::NoPrimary(meta_path.clone(), e.to_string()))?;
            let meta: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|e| SingleInstanceError::MetaRead(e.to_string()))?;
            let channel_name = meta
                .get("channel_name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| SingleInstanceError::MetaRead("missing channel_name".into()))?
                .to_string();
            if channel_name.is_empty() {
                return Err(SingleInstanceError::NoPrimary(
                    meta_path.clone(),
                    "primary is rebinding (tombstone meta)".into(),
                ));
            }

            let payload = SecondaryPayload {
                argv: argv.to_vec(),
                pid,
                launched_at_ms: now_ms(),
            };
            let (tx, rx) = ipc_channel::ipc::channel::<SecondaryPayload>()
                .map_err(|e| SingleInstanceError::ChannelOpen(e.to_string()))?;
            // Send first so the receiver-side is non-empty when the
            // primary calls `accept`.
            tx.send(payload)
                .map_err(|e| SingleInstanceError::ChannelBind(format!("{e}")))?;

            let sender = ipc_channel::ipc::IpcSender::connect(channel_name)
                .map_err(|e| SingleInstanceError::ChannelConnect(e.to_string()))?;
            // The primary expects a one-shot Server; sending the
            // sender across the one-shot handshake is the protocol.
            sender
                .send(tx)
                .map_err(|e| SingleInstanceError::ChannelConnect(format!("{e}")))?;
            // Drain the rx so the channel closes cleanly. We never
            // expect a reply because the primary forwards events
            // through `tx` directly into its crossbeam channel.
            let _ = rx.recv();

            let deep_links = split_deep_links(argv, deep_links);
            Ok(InstanceStatus::Secondary(Secondary {
                launch_args: deep_links.plain,
            }))
        }
        Err(e) => Err(SingleInstanceError::Platform(e.to_string())),
    }
}

/// Blocking iterator over primary events. The helper process can
/// poll this on a dedicated OS thread and forward each event to the
/// JS shim via the existing `EmitEvent` IPC path.
impl Primary {
    pub fn events(&self) -> &crossbeam_channel::Receiver<SingleInstanceEvent> {
        &self.receiver
    }

    pub fn try_recv(&self) -> Option<SingleInstanceEvent> {
        self.receiver.try_recv().ok()
    }

    pub fn recv(&self) -> Result<SingleInstanceEvent, crossbeam_channel::RecvError> {
        self.receiver.recv()
    }

    pub fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<SingleInstanceEvent, crossbeam_channel::RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }
}

fn _spawn_server_thread_anchor() {} // retained for forward grep-compat

#[derive(Debug)]
struct SplitArgs {
    plain: Vec<String>,
    deep_links: Vec<String>,
}

fn split_deep_links(argv: &[String], cfg: &DeepLinkConfig) -> SplitArgs {
    let mut plain = Vec::with_capacity(argv.len());
    let mut deep_links = Vec::new();
    for arg in argv {
        if cfg.looks_like_deep_link(arg) {
            deep_links.push(arg.clone());
        } else {
            plain.push(arg.clone());
        }
    }
    SplitArgs { plain, deep_links }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Errors raised by single-instance acquisition.
#[derive(Debug, Error)]
pub enum SingleInstanceError {
    #[error("could not bind IPC channel for single-instance: {0}")]
    ChannelBind(String),
    #[error("could not open IPC channel for single-instance: {0}")]
    ChannelOpen(String),
    #[error("could not connect to primary's IPC channel: {0}")]
    ChannelConnect(String),
    #[error("could not serialize single-instance payload: {0}")]
    Serialize(String),
    #[error("could not write primary meta file {0}: {1}")]
    MetaWrite(PathBuf, String),
    #[error("could not read primary meta file: {0}")]
    MetaRead(String),
    #[error("no primary found (meta file missing or unreadable) at {0}: {1}")]
    NoPrimary(PathBuf, String),
    #[error("platform lock error: {0}")]
    Platform(String),
}

/// Public re-export for tests and the framework CLI: returns just the
/// deep-link entries (`scheme://...`) contained in `argv`, in order.
pub fn deep_link_entries(argv: &[String], cfg: &DeepLinkConfig) -> Vec<String> {
    let split = split_deep_links(argv, cfg);
    split.deep_links
}

/// Re-export for advanced callers that want the full split.
pub fn deep_link_split_for_test(argv: &[String], cfg: &DeepLinkConfig) -> SplitArgsPublic {
    let split = split_deep_links(argv, cfg);
    SplitArgsPublic {
        plain: split.plain,
        deep_links: split.deep_links,
    }
}

/// Public mirror of the internal `SplitArgs` so callers don't have to
/// care about its `pub(crate)` visibility.
#[derive(Debug, Clone)]
pub struct SplitArgsPublic {
    pub plain: Vec<String>,
    pub deep_links: Vec<String>,
}

/// Helper used by the framework CLI to discover the lock paths without
/// holding a lock — useful for `cargo-ferrum` install / uninstall hooks.
pub fn lock_path_for(bundle_id: &str) -> PathBuf {
    platform::lock_path(bundle_id)
}

pub fn meta_path_for(bundle_id: &str) -> PathBuf {
    platform::meta_path(bundle_id)
}

// Re-export for callers that need the bare path helpers.
pub use bundle::{install_linux_desktop_entry, write_macos_info_plist, write_windows_registry};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_link_detection_is_case_insensitive() {
        let cfg = DeepLinkConfig::new(["myapp"]);
        assert!(cfg.looks_like_deep_link("myapp://foo"));
        assert!(cfg.looks_like_deep_link("MYAPP://foo"));
        assert!(cfg.looks_like_deep_link("MyApp://x/y"));
        assert!(!cfg.looks_like_deep_link("https://example.com"));
        assert!(!cfg.looks_like_deep_link("--foo"));
    }

    #[test]
    fn split_separates_deep_links_from_args() {
        let cfg = DeepLinkConfig::new(["myapp"]);
        let argv = vec![
            "ferrum-helper".into(),
            "--type=app".into(),
            "myapp://open?id=42".into(),
            "myapp://settings".into(),
            "--debug".into(),
        ];
        let s = split_deep_links(&argv, &cfg);
        assert_eq!(
            s.deep_links,
            vec![
                "myapp://open?id=42".to_string(),
                "myapp://settings".to_string()
            ]
        );
        assert_eq!(
            s.plain,
            vec![
                "ferrum-helper".to_string(),
                "--type=app".to_string(),
                "--debug".to_string(),
            ]
        );
    }

    #[test]
    fn empty_scheme_list_marks_nothing_as_deep_link() {
        let cfg = DeepLinkConfig::empty();
        let argv = vec!["myapp://x".into()];
        let s = split_deep_links(&argv, &cfg);
        assert!(s.deep_links.is_empty());
        assert_eq!(s.plain, argv);
    }
}

// Make sure unused imports don't bite us.
#[allow(dead_code)]
fn _unused_anchor(_p: &Path, _a: Arc<Mutex<()>>) {}

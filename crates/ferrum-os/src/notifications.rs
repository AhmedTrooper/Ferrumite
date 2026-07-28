//! Binds our internal action IDs to OS-level labels because notify-rust only understands string labels.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Weak};
use std::thread;

use notify_rust::{Notification, NotificationHandle as RawHandle, NotificationResponse, Timeout};
use uuid::Uuid;

use crate::config::OsServiceConfig;
use crate::error::{OsError, OsResult};

/// Tracks why a notification was closed so we can trigger the right UI callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// Differentiates active user dismissals from passive timeouts for analytics.
    Dismissed,
    /// Indicates the OS cleaned this up automatically after the timeout window.
    TimedOut,
    /// Catches edge cases where the OS force-closes notifications during shutdown.
    ClosedByUser,
}

impl CloseReason {
    pub fn as_wire(self) -> &'static str {
        match self {
            CloseReason::Dismissed => "dismissed",
            CloseReason::TimedOut => "timed-out",
            CloseReason::ClosedByUser => "user",
        }
    }
}

/// Wraps notification states into a unified enum so the IPC channel can process them in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationEvent {
    ActionInvoked { id: Uuid, action_id: String },
    Closed { id: Uuid, reason: CloseReason },
}

impl NotificationEvent {
    pub fn id(&self) -> Uuid {
        match self {
            NotificationEvent::ActionInvoked { id, .. } => *id,
            NotificationEvent::Closed { id, .. } => *id,
        }
    }
}

/// Couples the internal ID with the visible label to bridge the gap between our API and the OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationAction {
    pub id: String,
    pub label: String,
}

/// Bundles all notification parameters so we don't have a 7-argument function signature.
#[derive(Debug, Clone)]
pub struct NotificationSpec {
    pub title: String,
    pub body: String,
    pub icon: Option<PathBuf>,
    pub timeout_ms: Option<u32>,
    pub actions: Vec<NotificationAction>,
    /// Groups notifications by app so they don't spam the user's notification center.
    pub app_identifier: Option<String>,
    /// Supports Linux desktop environments that separate the summary from the main title.
    pub summary: Option<String>,
}

/// Uses a weak reference to the service so cancelling doesn't prevent the service from shutting down.
pub struct NotificationHandle {
    id: Uuid,
    service: Weak<NotificationService>,
}

impl NotificationHandle {
    /// Exposes the UUID so callers can match this handle to incoming IPC events.
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Delegates cancellation to the service so we don't need locks on the handle itself.
    pub fn cancel(&self) {
        if let Some(svc) = self.service.upgrade() {
            svc.cancel(self.id);
        }
    }
}

impl Drop for NotificationHandle {
    fn drop(&mut self) {
        // Leaves cleanup to the worker thread to prevent race conditions during drop.
    }
}

/// Stores the cancel flag alongside the action map to avoid multiple map lookups per notification.
struct ActionListeners {
    #[allow(dead_code)]
    label_to_id: BTreeMap<String, String>,
    cancelled: Arc<AtomicBool>,
}

impl ActionListeners {
    fn new(actions: &[NotificationAction], cancelled: Arc<AtomicBool>) -> Self {
        let mut label_to_id = BTreeMap::new();
        for a in actions {
            label_to_id.insert(a.label.clone(), a.id.clone());
        }
        Self {
            label_to_id: label_to_id,
            cancelled,
        }
    }
}

/// Centralizes notification state to prevent memory leaks from dangling worker threads.
pub struct NotificationService {
    config: Arc<OsServiceConfig>,
    /// Maps IDs to state using DashMap so worker threads can update concurrently without blocking.
    entries: dashmap::DashMap<Uuid, ActionListeners>,
    /// Buffers events so worker threads don't block if the frontend is slow to respond.
    event_tx: SyncSender<NotificationEvent>,
    /// Wrapped in a Mutex so we can move it to the IPC thread exactly once.
    event_rx: parking_lot::Mutex<Option<Receiver<NotificationEvent>>>,
    /// Signals worker threads to exit immediately during application shutdown.
    shutdown: Arc<AtomicBool>,
}

impl NotificationService {
    pub(crate) fn new(config: Arc<OsServiceConfig>) -> Arc<Self> {
        // Caps the channel at 256 to prevent memory exhaustion if the IPC bridge stalls.
        let (event_tx, event_rx) = std::sync::mpsc::sync_channel::<NotificationEvent>(256);
        Arc::new(Self {
            config,
            entries: dashmap::DashMap::new(),
            event_rx: parking_lot::Mutex::new(Some(event_rx)),
            event_tx,
            shutdown: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Exposes the internal map size so tests can verify we aren't leaking notification state.
    pub fn tracked_count(&self) -> usize {
        self.entries.len()
    }

    /// Consumes the receiver so multiple systems don't accidentally try to drain the same channel.
    pub fn take_event_receiver(&self) -> Option<Receiver<NotificationEvent>> {
        self.event_rx.lock().take()
    }

    /// Sets a shared atomic flag because we can't safely interrupt the OS-level wait block.
    pub fn cancel(&self, id: Uuid) {
        if let Some(entry) = self.entries.get(&id) {
            entry.value().cancelled.store(true, Ordering::SeqCst);
        }
    }

    /// Registers the notification state before calling the OS to prevent race conditions with fast clicks.
    pub fn send(self: &Arc<Self>, spec: NotificationSpec) -> OsResult<NotificationHandle> {
        if spec.title.is_empty() {
            return Err(OsError::InvalidArgument(
                "notification title is empty".into(),
            ));
        }
        let id = Uuid::new_v4();
        let timeout_ms = spec
            .timeout_ms
            .unwrap_or(self.config.default_notification_timeout_ms);
        let label_to_id: BTreeMap<String, String> = spec
            .actions
            .iter()
            .map(|a| (a.label.clone(), a.id.clone()))
            .collect();
        let actions = spec.actions.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.entries.insert(
            id,
            ActionListeners::new(&spec.actions, Arc::clone(&cancelled)),
        );

        let mut n = Notification::new();
        n.summary(spec.summary.as_deref().unwrap_or(&spec.title))
            .body(&spec.body)
            .appname(spec.app_identifier.as_deref().unwrap_or("Ferrumite"))
            .timeout(Timeout::Milliseconds(timeout_ms));
        if let Some(icon) = spec.icon.as_deref() {
            n.icon(&icon.to_string_lossy());
        }
        for a in &actions {
            // Duplicates the label as the identifier because notify-rust's API requires both.
            n.action(&a.label, &a.label);
        }

        let raw = n.show().map_err(|e| {
            self.entries.remove(&id);
            OsError::Backend(format!("notify-rust show: {e}"))
        })?;
        spawn_action_worker(
            Arc::clone(self),
            id,
            raw,
            label_to_id,
            timeout_ms,
            cancelled,
            self.shutdown.clone(),
        );
        Ok(NotificationHandle {
            id,
            service: Arc::downgrade(self),
        })
    }
}

impl Drop for NotificationService {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

fn spawn_action_worker(
    service: Arc<NotificationService>,
    id: Uuid,
    raw: RawHandle,
    #[allow(dead_code)] label_to_id: BTreeMap<String, String>,
    _timeout_ms: u32,
    cancelled: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
) {
    let tx = service.event_tx.clone();
    let tx_for_closure = tx.clone();
    let cancelled_for_closure = cancelled.clone();
    let shutdown_for_closure = shutdown.clone();
    thread::Builder::new()
        .name(format!("ferrum-os-notify-{}", id.simple()))
        .spawn(move || {
            if shutdown.load(Ordering::SeqCst) {
                return;
            }
            // Blocks on the OS response to keep the thread alive until the notification resolves.
            let result = raw.wait_for_response(move |resp: &NotificationResponse| {
                if shutdown_for_closure.load(Ordering::SeqCst)
                    || cancelled_for_closure.load(Ordering::SeqCst)
                {
                    return;
                }
                match resp {
                    NotificationResponse::Action(key) => {
                        if let Some(action_id) = label_to_id.get(key).cloned() {
                            let _ = tx_for_closure
                                .send(NotificationEvent::ActionInvoked { id, action_id });
                        }
                    }
                    NotificationResponse::Default => {
                        // Translates a generic body click into a default action so JS can handle it uniformly.
                        let _ = tx_for_closure.send(NotificationEvent::ActionInvoked {
                            id,
                            action_id: "default".into(),
                        });
                    }
                    NotificationResponse::Reply(_) => {
                        // Maps macOS inline replies to a specific action ID to support quick responses.
                        let _ = tx_for_closure.send(NotificationEvent::ActionInvoked {
                            id,
                            action_id: "reply".into(),
                        });
                    }
                    NotificationResponse::Closed(_) => {
                        // Ignores explicit close events here because the outer block handles all cleanup.
                    }
                }
            });
            if shutdown.load(Ordering::SeqCst) {
                service.entries.remove(&id);
                return;
            }
            let reason = if cancelled.load(Ordering::SeqCst) {
                CloseReason::Dismissed
            } else {
                match result {
                    Ok(_) => CloseReason::Dismissed,
                    Err(_) => CloseReason::ClosedByUser,
                }
            };
            let _ = tx.send(NotificationEvent::Closed { id, reason });
            service.entries.remove(&id);
        })
        .expect("spawn notification worker");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_reason_wire_strings() {
        assert_eq!(CloseReason::Dismissed.as_wire(), "dismissed");
        assert_eq!(CloseReason::TimedOut.as_wire(), "timed-out");
        assert_eq!(CloseReason::ClosedByUser.as_wire(), "user");
    }

    #[test]
    fn label_to_id_lookup() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let actions = vec![
            NotificationAction {
                id: "view".into(),
                label: "View".into(),
            },
            NotificationAction {
                id: "dismiss".into(),
                label: "Dismiss".into(),
            },
        ];
        let listeners = ActionListeners::new(&actions, cancelled);
        assert_eq!(listeners.label_to_id.get("View").unwrap(), "view");
        assert_eq!(listeners.label_to_id.get("Dismiss").unwrap(), "dismiss");
    }

    #[test]
    fn empty_title_rejected() {
        let cfg = Arc::new(OsServiceConfig::default());
        let svc = NotificationService::new(cfg);
        let spec = NotificationSpec {
            title: String::new(),
            body: "hi".into(),
            icon: None,
            timeout_ms: None,
            actions: vec![],
            app_identifier: None,
            summary: None,
        };
        let res = svc.send(spec);
        assert!(matches!(res, Err(OsError::InvalidArgument(_))));
    }

    #[test]
    fn event_receiver_handed_out_once() {
        let cfg = Arc::new(OsServiceConfig::default());
        let svc = NotificationService::new(cfg);
        assert!(svc.take_event_receiver().is_some());
        assert!(svc.take_event_receiver().is_none());
    }

    #[test]
    fn cancel_unknown_id_is_noop() {
        let cfg = Arc::new(OsServiceConfig::default());
        let svc = NotificationService::new(cfg);
        svc.cancel(Uuid::new_v4()); // should not panic
    }
}

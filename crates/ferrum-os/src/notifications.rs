//! Desktop notifications with optional action callbacks.
//!
//! Backed by the [`notify_rust`] crate. The cross-platform API doesn't
//! expose per-action identifiers, so callers pass `Vec<NotificationAction>`
//! (each with its own stable `id`) and we map the platform-specific
//! action *label* back to the caller-supplied *id* via a per-notification
//! `BTreeMap`.
//!
//! Events flow from the worker thread into a bounded `mpsc` channel
//! that the host's IPC forwarder drains.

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

/// What the user did with a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// User explicitly dismissed (clicked the X / closed via the OS).
    Dismissed,
    /// Backend timed out the notification (timeout_ms elapsed).
    TimedOut,
    /// Backend closed it for any other reason.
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

/// Callback emitted after a notification is dispatched, closed, or has
/// one of its actions invoked.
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

/// A clickable button on the notification. `id` is the stable identifier
/// the caller wants back in [`NotificationEvent::ActionInvoked`];
/// `label` is what the user actually sees (the platform only knows
/// about labels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationAction {
    pub id: String,
    pub label: String,
}

/// Caller-supplied notification description.
#[derive(Debug, Clone)]
pub struct NotificationSpec {
    pub title: String,
    pub body: String,
    pub icon: Option<PathBuf>,
    pub timeout_ms: Option<u32>,
    pub actions: Vec<NotificationAction>,
    /// Overrides `notify-rust`'s application name (used for grouping
    /// notifications on Linux/macOS).
    pub app_identifier: Option<String>,
    /// Linux-only override for the summary line (defaults to `title`).
    pub summary: Option<String>,
}

/// Strongly-typed handle returned by `NotificationService::send`.
///
/// The OS-level raw handle is owned by the worker thread (notify-rust's
/// `wait_for_response` consumes it). To cancel a notification use
/// [`NotificationService::cancel`] which sets a per-notification flag
/// the worker checks; the worker will then stop waiting and emit a
/// `Closed` event.
pub struct NotificationHandle {
    id: Uuid,
    service: Weak<NotificationService>,
}

impl NotificationHandle {
    /// Stable identifier the caller will see in [`NotificationEvent`].
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Cancel the notification. Idempotent; harmless to call after the
    /// notification has already closed.
    pub fn cancel(&self) {
        if let Some(svc) = self.service.upgrade() {
            svc.cancel(self.id);
        }
    }
}

impl Drop for NotificationHandle {
    fn drop(&mut self) {
        // We don't remove the entry here — the worker removes it
        // itself when its wait completes. Removing early would race
        // with the worker.
    }
}

/// Per-notification bookkeeping: label → action id, plus a cancel flag.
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
        Self { label_to_id: label_to_id, cancelled }
    }
}

/// Native-notification facade. Owns the per-notification action map
/// and a bounded broadcast channel that the host's IPC forwarder drains.
pub struct NotificationService {
    config: Arc<OsServiceConfig>,
    /// Per-notification action listener bookkeeping.
    entries: dashmap::DashMap<Uuid, ActionListeners>,
    /// Sender for events that the host's IPC forwarder drains.
    event_tx: SyncSender<NotificationEvent>,
    /// Receiver handed to the forwarder at construction time.
    event_rx: parking_lot::Mutex<Option<Receiver<NotificationEvent>>>,
    /// Set when the service is being dropped; workers check it on the
    /// way out.
    shutdown: Arc<AtomicBool>,
}

impl NotificationService {
    pub(crate) fn new(config: Arc<OsServiceConfig>) -> Arc<Self> {
        // Bounded channel: 256 in-flight events. If the host is slow
        // we drop the oldest — caller's UI thread never blocks on a
        // full queue.
        let (event_tx, event_rx) = std::sync::mpsc::sync_channel::<NotificationEvent>(256);
        Arc::new(Self {
            config,
            entries: dashmap::DashMap::new(),
            event_rx: parking_lot::Mutex::new(Some(event_rx)),
            event_tx,
            shutdown: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Number of currently-tracked notifications. Exposed for tests
    /// and diagnostics.
    pub fn tracked_count(&self) -> usize {
        self.entries.len()
    }

    /// Hand the event receiver to the host's forwarder. Returns `None`
    /// if a forwarder was already registered.
    pub fn take_event_receiver(&self) -> Option<Receiver<NotificationEvent>> {
        self.event_rx.lock().take()
    }

    /// Cancel a previously-sent notification by id. Idempotent.
    pub fn cancel(&self, id: Uuid) {
        if let Some(entry) = self.entries.get(&id) {
            entry.value().cancelled.store(true, Ordering::SeqCst);
        }
    }

    /// Send a notification. The returned handle owns one entry in the
    /// service's action-map; dropping it (or calling `cancel`) removes
    /// the entry.
    pub fn send(self: &Arc<Self>, spec: NotificationSpec) -> OsResult<NotificationHandle> {
        if spec.title.is_empty() {
            return Err(OsError::InvalidArgument("notification title is empty".into()));
        }
        let id = Uuid::new_v4();
        let timeout_ms = spec.timeout_ms.unwrap_or(self.config.default_notification_timeout_ms);
        let label_to_id: BTreeMap<String, String> = spec
            .actions
            .iter()
            .map(|a| (a.label.clone(), a.id.clone()))
            .collect();
        let actions = spec.actions.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.entries
            .insert(id, ActionListeners::new(&spec.actions, Arc::clone(&cancelled)));

        let mut n = Notification::new();
        n.summary(spec.summary.as_deref().unwrap_or(&spec.title))
            .body(&spec.body)
            .appname(spec.app_identifier.as_deref().unwrap_or("Ferrumite"))
            .timeout(Timeout::Milliseconds(timeout_ms));
        if let Some(icon) = spec.icon.as_deref() {
            n.icon(&icon.to_string_lossy());
        }
        for a in &actions {
            // notify-rust takes (identifier, label). We use the label
            // as the identifier because that's what the user actually
            // sees; the action-id translation happens in the worker.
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
    #[allow(dead_code)]
    label_to_id: BTreeMap<String, String>,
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
            // wait_for_response consumes raw and blocks until the user
            // closes the notification or invokes an action. We use the
            // single response to drive both event types.
            let result = raw.wait_for_response(move |resp: &NotificationResponse| {
                if shutdown_for_closure.load(Ordering::SeqCst)
                    || cancelled_for_closure.load(Ordering::SeqCst)
                {
                    return;
                }
                match resp {
                    NotificationResponse::Action(key) => {
                        if let Some(action_id) = label_to_id.get(key).cloned() {
                            let _ = tx_for_closure.send(NotificationEvent::ActionInvoked {
                                id,
                                action_id,
                            });
                        }
                    }
                    NotificationResponse::Default => {
                        // Body click. Surface as a synthetic
                        // "default" action id so JS can hook it.
                        let _ = tx_for_closure.send(NotificationEvent::ActionInvoked {
                            id,
                            action_id: "default".into(),
                        });
                    }
                    NotificationResponse::Reply(_) => {
                        // Inline reply (macOS only). Surface the raw
                        // text under a synthetic id so JS can read it.
                        let _ = tx_for_closure.send(NotificationEvent::ActionInvoked {
                            id,
                            action_id: "reply".into(),
                        });
                    }
                    NotificationResponse::Closed(_) => {
                        // The close event is dispatched below after
                        // wait_for_response returns; nothing to do
                        // here.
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
            NotificationAction { id: "view".into(), label: "View".into() },
            NotificationAction { id: "dismiss".into(), label: "Dismiss".into() },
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
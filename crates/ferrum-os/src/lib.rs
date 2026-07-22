//! Ferrumite's native OS bridge layer.
//!
//! Public surface:
//!
//! - [`NotificationService`] — cross-platform desktop notifications with
//!   action callbacks (notify-rust).
//! - [`DialogService`] — native open/save/folder/message dialogs (rfd).
//! - [`ClipboardService`] — system clipboard text + RGBA image access
//!   (arboard).
//! - [`OsServices`] — aggregate container created by `FerrumEngineCore`.
//!
//! Every limit and default is configurable through [`OsServiceConfig`].
//! Nothing is silently hardcoded into individual operations; callers may
//! construct an explicit config or opt into environment fallbacks via
//! [`OsServices::from_env`].

pub mod clipboard;
pub mod config;
pub mod dialogs;
pub mod error;
pub mod notifications;
pub mod service;
pub mod shell;

pub use clipboard::{ClipboardImage, ClipboardService, validate_clipboard_image};
pub use config::{
    DEFAULT_CLIPBOARD_IMAGE_MAX_BYTES, DEFAULT_CLIPBOARD_IMAGE_MAX_PIXELS,
    DEFAULT_CLIPBOARD_IMAGE_WARNING_BYTES, DEFAULT_DIALOG_TITLE,
    DEFAULT_NOTIFICATION_TIMEOUT_MS, OsServiceConfig,
};
pub use dialogs::{
    DialogFilter, DialogService, MessageLevelKind, MessageOpts, MessageResponse,
    OpenFileOpts, OpenFolderOpts, SaveFileOpts,
};
pub use error::{OsError, OsResult};
pub use notifications::{
    CloseReason, NotificationAction, NotificationEvent, NotificationHandle,
    NotificationService, NotificationSpec,
};
pub use service::OsServices;
pub use shell::ShellService;
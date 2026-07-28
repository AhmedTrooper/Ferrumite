//! Abstracts native OS capabilities behind a unified interface to keep the core engine platform-agnostic.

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
    DEFAULT_CLIPBOARD_IMAGE_WARNING_BYTES, DEFAULT_DIALOG_TITLE, DEFAULT_NOTIFICATION_TIMEOUT_MS,
    OsServiceConfig,
};
pub use dialogs::{
    DialogFilter, DialogService, MessageLevelKind, MessageOpts, MessageResponse, OpenFileOpts,
    OpenFolderOpts, SaveFileOpts,
};
pub use error::{OsError, OsResult};
pub use notifications::{
    CloseReason, NotificationAction, NotificationEvent, NotificationHandle, NotificationService,
    NotificationSpec,
};
pub use service::OsServices;
pub use shell::ShellService;

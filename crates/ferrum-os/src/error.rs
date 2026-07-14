//! Error types for the OS-bridge layer.

use thiserror::Error;

/// Errors raised by every [`ferrum_os`] service.
#[derive(Debug, Error)]
pub enum OsError {
    /// The native backend (notify-rust, rfd, arboard) returned an error
    /// we couldn't translate.
    #[error("native backend: {0}")]
    Backend(String),

    /// The caller supplied a malformed or out-of-range payload (e.g. an
    /// RGBA image with the wrong byte length, a notification with no
    /// title, or a `timeout_ms` that can't be represented).
    #[error("invalid payload: {0}")]
    InvalidPayload(String),

    /// Operation requested but no backend is available (e.g. clipboard
    /// read on a headless CI runner without `xclip`/`wl-copy`).
    #[error("no backend available: {0}")]
    NoBackend(String),

    /// The caller passed an empty or otherwise rejected identifier
    /// (e.g. empty dialog title when one is required by the OS).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

pub type OsResult<T> = std::result::Result<T, OsError>;
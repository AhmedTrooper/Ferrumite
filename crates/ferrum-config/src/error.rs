//! Error types for the config + secret crates.

use std::io;

use serde_json::Error as JsonError;
use thiserror::Error;

/// Errors raised by the [`ConfigStore`](crate::ConfigStore).
#[derive(Debug, Error)]
pub enum ConfigError {
    /// I/O failure while reading or writing the on-disk config file.
    #[error("config io: {0}")]
    Io(#[from] io::Error),

    /// JSON (de)serialization failed.
    #[error("config json: {0}")]
    Json(#[from] JsonError),

    /// The requested config path was not found at the requested scope.
    #[error("config path not found: {0}")]
    NotFound(String),

    /// The caller tried to set a value at an illegal path (e.g. empty
    /// key segment).
    #[error("invalid config path: {0}")]
    InvalidPath(String),

    /// The watcher could not subscribe to filesystem events.
    #[error("filesystem watcher failed: {0}")]
    Watcher(String),
}

/// Errors raised by the [`SecretStore`](crate::SecretStore).
#[derive(Debug, Error)]
pub enum SecretError {
    /// The OS keyring returned an error we couldn't translate.
    #[error("keyring backend: {0}")]
    Backend(String),

    /// Caller asked for a key that isn't stored.
    #[error("secret not found: {0}")]
    NotFound(String),

    /// Secret material was malformed (e.g. invalid UTF-8).
    #[error("malformed secret: {0}")]
    Malformed(String),

    /// Operation denied by the OS (e.g. user rejected keyring prompt).
    #[error("access denied: {0}")]
    AccessDenied(String),

    /// No backend was found on the host OS — we have no plaintext fallback
    /// storage and refused to silently downgrade.
    #[error("no keyring backend available")]
    NoBackend,
}

pub type ConfigResult<T> = std::result::Result<T, ConfigError>;
pub type SecretResult<T> = std::result::Result<T, SecretError>;

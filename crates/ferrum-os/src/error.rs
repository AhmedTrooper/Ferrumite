//! Centralizes OS-bridge error handling to provide unified errors across platform implementations.

use thiserror::Error;

/// Centralized error type ensures consistent error reporting across all native backends.
#[derive(Debug, Error)]
pub enum OsError {
    /// Wraps opaque native errors so the caller receives a unified format.
    #[error("native backend: {0}")]
    Backend(String),

    /// Validates data bounds at the bridge layer to prevent native crashes.
    #[error("invalid payload: {0}")]
    InvalidPayload(String),

    /// Handles headless or missing dependencies gracefully to avoid panics.
    #[error("no backend available: {0}")]
    NoBackend(String),

    /// Ensures required OS parameters are present before invoking native APIs.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

pub type OsResult<T> = std::result::Result<T, OsError>;

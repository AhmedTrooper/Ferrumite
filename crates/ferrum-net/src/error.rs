//! Consolidates proxy-related failures into a unified error enum to simplify higher-level error handling.

use std::io;

use thiserror::Error;

/// Top-level error for the proxy layer.
#[derive(Debug, Error)]
pub enum ProxyError {
    /// The requested URL was malformed or missing a host.
    #[error("invalid url: {0}")]
    InvalidUrl(String),

    /// The configured PAC script failed to evaluate for the given URL.
    #[error("pac evaluation failed: {0}")]
    PacFailed(String),

    /// The configured proxy endpoint is unreachable or invalid.
    #[error("bad proxy endpoint: {0}")]
    BadProxy(String),

    /// The underlying HTTP client returned an error.
    #[error("http error: {0}")]
    Http(String),

    /// No proxy resolver was registered for the requested scope.
    #[error("no proxy resolver registered for scope")]
    NoResolver,

    /// Underlying I/O error (only used by std-only helpers).
    #[error("io error: {0}")]
    Io(#[from] io::Error),

    /// JSON (de)serialization failed.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Result alias for proxy operations.
pub type ProxyResult<T> = std::result::Result<T, ProxyError>;

//! Proxy source kinds.
//!
//! A `ProxySource` is *how* a proxy decision came to be — manual config,
//! system settings, WPAD, PAC, etc. The kind is informational; the actual
//! decision logic lives in [`ProxyResolver`](crate::resolver::ProxyResolver).

use serde::{Deserialize, Serialize};

/// Where a proxy configuration originated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxySourceKind {
    /// Proxy explicitly disabled for this scope.
    Off,
    /// Hard-coded by the developer (RUST-side or JS-side).
    Manual,
    /// Detected from the operating system (e.g. macOS System Preferences).
    System,
    /// Resolved via Web Proxy Auto-Discovery.
    Wpad,
    /// Resolved by evaluating a PAC script (synchronous or fetched).
    Pac,
    /// Inherited from a parent scope (e.g. window from app, app from global).
    Inherited,
}

/// A tagged source entry — kept opaque to consumers; the resolver knows what
/// to do with each kind.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxySource {
    pub kind: ProxySourceKind,
    /// Optional human-readable label (e.g. PAC URL, WPAD origin).
    pub label: Option<String>,
}
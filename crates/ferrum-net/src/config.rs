//! Proxy configuration and scopes.
//!
//! The proxy layer is built around the idea of layered scopes. Each call
//! to `fetch` carries a scope (call, window, app, global) that determines
//! which proxy configuration is consulted. Higher-priority scopes override
//! lower ones.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::no_proxy::NoProxyMatcher;
use crate::source::ProxySourceKind;

/// Where in the resolution hierarchy this configuration sits.
///
/// Scopes are evaluated from most-specific to least-specific. The first
/// non-`Off` source wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyScope {
    /// Per-call override (e.g. `ferrum.net.fetch(url, { proxy: ... })`).
    Call,
    /// Scoped to a single window.
    Window,
    /// Scoped to the entire app process.
    App,
    /// Global default consulted when no other scope applies.
    Global,
}

/// A single proxy rule the resolver may consult.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    /// Which scope this config belongs to.
    pub scope: ProxyScope,
    /// Optional stable id (window label, app id, ...). `None` for `Call`/`Global`.
    pub scope_id: Option<String>,
    /// Where this config came from (manual, PAC, system, ...).
    pub kind: ProxySourceKind,
    /// HTTP proxy, if any.
    pub http: Option<Url>,
    /// HTTPS proxy, if any. Falls back to `http` when unset.
    pub https: Option<Url>,
    /// Proxy applied to all schemes when scheme-specific proxies are unset.
    pub fallback: Option<Url>,
    /// No-proxy matcher (hostnames/IPs/CIDRs that must bypass the proxy).
    pub no_proxy: NoProxyMatcher,
}

impl ProxyConfig {
    /// Construct an empty config (proxy disabled).
    pub fn off(scope: ProxyScope) -> Self {
        Self {
            scope,
            scope_id: None,
            kind: ProxySourceKind::Off,
            http: None,
            https: None,
            fallback: None,
            no_proxy: NoProxyMatcher::default(),
        }
    }

    /// Return the proxy URL that should handle `url`, honouring scheme-specific rules.
    pub fn pick(&self, url: &Url) -> Option<&Url> {
        if self.no_proxy.matches(url) {
            return None;
        }
        match url.scheme() {
            "http" => self.http.as_ref().or(self.fallback.as_ref()),
            "https" | "wss" => self
                .https
                .as_ref()
                .or(self.http.as_ref())
                .or(self.fallback.as_ref()),
            "ws" => self.http.as_ref().or(self.fallback.as_ref()),
            "socks" | "socks5" | "socks5h" => self.fallback.as_ref(),
            _ => self.fallback.as_ref(),
        }
    }
}

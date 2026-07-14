//! Proxy resolver.
//!
//! The resolver walks the four-scope hierarchy (call → window → app → global)
//! and returns a single [`ProxyDecision`] for a URL. It is intentionally
//! trait-based so the host application can override any level (e.g. an
//! in-house "tenant override" policy, a SaaS control plane, etc.).
//!
//! Scope fallback order:
//!  1. Call — supplied in the `ferrum.net.fetch(url, { proxy: ... })` call.
//!  2. Window — config tied to the window that initiated the request.
//!  3. App — config tied to the running app process.
//!  4. Global — config from `ferrum.config.proxy` or system settings.
//!
//! The first scope that returns `Some(decision)` wins. `Off` is treated as
//! "no opinion" at that scope (so the next scope is consulted).

use std::sync::Arc;

use parking_lot::RwLock;
use url::Url;

use crate::config::{ProxyConfig, ProxyScope};
use crate::error::{ProxyError, ProxyResult};
use crate::source::ProxySourceKind;

/// The decision returned by a resolver for a specific URL.
#[derive(Debug, Clone)]
pub enum ProxyDecision {
    /// Send the request directly without any proxy.
    Direct,
    /// Route the request through the given proxy URL.
    Proxy(Url),
    /// Route through a chain of proxies (semicolon-separated PAC directives).
    Chain(Vec<Url>),
}

impl ProxyDecision {
    /// Return `true` when this decision is "no proxy".
    pub fn is_direct(&self) -> bool {
        matches!(self, ProxyDecision::Direct)
    }
}

/// Trait implemented by anything that can resolve a URL into a proxy decision.
///
/// The resolver is asked in turn for each scope; the first non-`None` answer
/// is used. Returning `Ok(None)` means "I have no opinion at this scope".
///
/// This trait is intentionally synchronous — callers that need to run it on
/// a thread pool can wrap calls with `tokio::task::spawn_blocking`. Keeping
/// it sync lets embedders plug in PAC scripts that aren't `Send`.
///
/// Resolvers must be `Send + Sync` because they typically live inside an
/// `Arc` stored on the engine core. boa_engine-backed resolvers (PAC) are
/// held behind a `PacResolver` wrapper that compiles the script inline per
/// call, so they don't store the `!Send` Context in a field.
pub trait ProxyResolver: Send + Sync + 'static {
    /// Resolve the call-scope override (highest priority).
    fn resolve_call(&self, override_cfg: Option<&ProxyConfig>) -> Option<ProxyDecision> {
        override_cfg.and_then(pick_from_config)
    }

    /// Resolve the window-scope config.
    fn resolve_window(&self, window_label: Option<&str>) -> ProxyResult<Option<ProxyDecision>>;

    /// Resolve the app-scope config.
    fn resolve_app(&self) -> ProxyResult<Option<ProxyDecision>>;

    /// Resolve the global-scope config (lowest priority).
    fn resolve_global(&self) -> ProxyResult<Option<ProxyDecision>>;

    /// Walk the four-scope hierarchy and return the first non-`None` decision.
    fn resolve_for_url(
        &self,
        window_label: Option<&str>,
        override_cfg: Option<&ProxyConfig>,
    ) -> ProxyResult<ProxyDecision> {
        if let Some(d) = self.resolve_call(override_cfg) {
            return Ok(d);
        }
        if let Some(d) = self.resolve_window(window_label)? {
            return Ok(d);
        }
        if let Some(d) = self.resolve_app()? {
            return Ok(d);
        }
        if let Some(d) = self.resolve_global()? {
            return Ok(d);
        }
        Ok(ProxyDecision::Direct)
    }
}

fn pick_from_config(cfg: &ProxyConfig) -> Option<ProxyDecision> {
    if matches!(cfg.kind, ProxySourceKind::Off) {
        return Some(ProxyDecision::Direct);
    }
    cfg.fallback.as_ref().map(|u| ProxyDecision::Proxy(u.clone()))
}

/// Default resolver — backed by four in-memory configs.
pub struct StaticResolver {
    call: RwLock<Option<ProxyConfig>>,
    window: RwLock<Option<ProxyConfig>>,
    app: RwLock<Option<ProxyConfig>>,
    global: RwLock<Option<ProxyConfig>>,
}

impl Default for StaticResolver {
    fn default() -> Self {
        Self {
            call: RwLock::new(None),
            window: RwLock::new(None),
            app: RwLock::new(None),
            global: RwLock::new(None),
        }
    }
}

impl StaticResolver {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Install a config at a specific scope. Passing `None` clears the scope.
    pub fn install(&self, scope: ProxyScope, config: Option<ProxyConfig>) {
        let slot = match scope {
            ProxyScope::Call => &self.call,
            ProxyScope::Window => &self.window,
            ProxyScope::App => &self.app,
            ProxyScope::Global => &self.global,
        };
        *slot.write() = config;
    }

    /// Read-only access to the four slots.
    pub fn snapshot(&self) -> [Option<ProxyConfig>; 4] {
        [
            self.call.read().clone(),
            self.window.read().clone(),
            self.app.read().clone(),
            self.global.read().clone(),
        ]
    }
}

impl ProxyResolver for StaticResolver {
    fn resolve_window(
        &self,
        window_label: Option<&str>,
    ) -> ProxyResult<Option<ProxyDecision>> {
        if let Some(cfg) = self.window.read().as_ref() {
            if cfg.scope_id.is_none() || cfg.scope_id.as_deref() == window_label {
                return Ok(pick_from_config(cfg));
            }
        }
        Ok(None)
    }

    fn resolve_app(&self) -> ProxyResult<Option<ProxyDecision>> {
        Ok(self.app.read().as_ref().and_then(pick_from_config))
    }

    fn resolve_global(&self) -> ProxyResult<Option<ProxyDecision>> {
        Ok(self.global.read().as_ref().and_then(pick_from_config))
    }
}

/// Parse a PAC directive string into a [`ProxyDecision`].
///
/// The grammar is: `"DIRECT"`, `"PROXY host:port"`, `"SOCKS5 host:port"`,
/// `"HTTPS host:port"`, or a semicolon-separated chain of those.
pub fn parse_pac_directive(s: &str) -> ProxyDecision {
    let mut proxies = Vec::new();
    let mut direct = false;
    for token in s.split(';').map(str::trim).filter(|t| !t.is_empty()) {
        if token.eq_ignore_ascii_case("DIRECT") {
            direct = true;
            continue;
        }
        let (kind, rest) = token
            .split_once(char::is_whitespace)
            .unwrap_or((token, ""));
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        let scheme = match kind.to_ascii_uppercase().as_str() {
            "PROXY" | "HTTP" => "http",
            "HTTPS" => "http", // reqwest will upgrade via CONNECT
            "SOCKS" | "SOCKS5" => "socks5",
            "SOCKS4" => "socks4",
            _ => continue,
        };
        let url_str = if rest.contains("://") {
            rest.to_string()
        } else {
            format!("{scheme}://{rest}")
        };
        if let Ok(parsed) = Url::parse(&url_str) {
            proxies.push(parsed);
        }
    }
    if proxies.is_empty() {
        ProxyDecision::Direct
    } else if direct {
        ProxyDecision::Chain(proxies)
    } else {
        ProxyDecision::Proxy(proxies.remove(0))
    }
}

/// Re-export so callers don't have to import from `pac` directly.
pub use crate::pac::PacScript;

#[allow(dead_code)]
fn _unused_proxy_error(_: ProxyError) {}
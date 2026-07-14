//! The high-level `ProxyRegistry` — the single object the rest of the
//! framework talks to. Wraps a [`StaticResolver`] (for the four explicit
//! scopes) and stashes the PAC source string. The PAC runtime
//! (`boa_engine::Context`) is `!Send`, so we keep it out of the registry
//! entirely — [`ProxyClient`] compiles the script lazily on first use
//! and caches it on the client, which is created in the same thread
//! that consumes it.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use url::Url;

use crate::client::ProxyClient;
use crate::config::{ProxyConfig, ProxyScope};
use crate::error::{ProxyError, ProxyResult};
use crate::no_proxy::NoProxyMatcher;
use crate::resolver::StaticResolver;
use crate::source::ProxySourceKind;

/// The shared proxy state held by the engine core.
///
/// `ProxyRegistry` is intentionally `Send + Sync` so it can be stored on
/// the engine core alongside other framework state. The PAC runtime
/// (boa) is `!Send` and is built on demand by [`ProxyClient`].
pub struct ProxyRegistry {
    static_resolver: Arc<StaticResolver>,
    /// PAC script source. Empty string means "no PAC".
    pac_source: RwLock<Option<String>>,
    /// One cached client per caller identity so window-scoped configs work.
    clients: RwLock<HashMap<String, ProxyClient>>,
}

impl ProxyRegistry {
    /// Create an empty registry. No proxy is configured by default — every
    /// request goes direct until JS or Rust installs one.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            static_resolver: StaticResolver::new(),
            pac_source: RwLock::new(None),
            clients: RwLock::new(HashMap::new()),
        })
    }

    /// Install (or clear) the proxy config at `scope`.
    pub fn install(&self, scope: ProxyScope, config: Option<ProxyConfig>) {
        self.static_resolver.install(scope, config);
    }

    /// Install (or replace) the PAC script source. Compilation happens
    /// lazily on the first request that actually uses it.
    pub fn install_pac_source(&self, source: Option<String>) {
        *self.pac_source.write() = source;
    }

    /// Read the currently-installed PAC source, if any.
    pub fn pac_source(&self) -> Option<String> {
        self.pac_source.read().clone()
    }

    /// Underlying static resolver — exposed for diagnostics and tests.
    pub fn static_resolver(&self) -> &Arc<StaticResolver> {
        &self.static_resolver
    }

    /// Build a [`ProxyConfig`] from the wire-format fields the IPC layer
    /// hands us. Returns `Err` when an URL string fails to parse.
    pub fn build_config(
        scope: ProxyScope,
        scope_id: Option<String>,
        kind: ProxySourceKind,
        http: Option<String>,
        https: Option<String>,
        fallback: Option<String>,
        no_proxy: Option<String>,
    ) -> ProxyResult<ProxyConfig> {
        let parse = |s: &str| -> ProxyResult<Url> {
            Url::parse(s).map_err(|e| ProxyError::InvalidUrl(e.to_string()))
        };
        Ok(ProxyConfig {
            scope,
            scope_id,
            kind,
            http: http.map(|s| parse(&s)).transpose()?,
            https: https.map(|s| parse(&s)).transpose()?,
            fallback: fallback.map(|s| parse(&s)).transpose()?,
            no_proxy: match no_proxy.as_deref() {
                Some(s) => NoProxyMatcher::parse(s),
                None => NoProxyMatcher::default(),
            },
        })
    }

    /// Build a [`ProxyClient`] keyed by `caller` (typically a window label).
    /// Repeated calls with the same key return clones of the same client.
    pub fn client(self: &Arc<Self>, caller: Option<String>) -> ProxyResult<ProxyClient> {
        let key = caller.clone().unwrap_or_else(|| "<default>".into());
        if let Some(c) = self.clients.read().get(&key) {
            return Ok(c.clone());
        }
        let pac_source = self.pac_source.read().clone();
        let client = ProxyClient::new(self.static_resolver.clone(), pac_source, caller)?;
        self.clients.write().insert(key, client.clone());
        Ok(client)
    }
}
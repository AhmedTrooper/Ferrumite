//! Wraps reqwest to inject dynamic PAC script evaluation into the request lifecycle.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use reqwest::{Client, ClientBuilder, IntoUrl, Method, Proxy, RequestBuilder};

use crate::error::{ProxyError, ProxyResult};
use crate::resolver::{ProxyDecision, ProxyResolver, StaticResolver};

/// Holds cached clients to avoid rebuilding TCP connection pools per request.
struct ClientState {
    /// Lazily resolves proxy settings since PAC boa_engine contexts cannot be shared across threads.
    resolver: RwLock<Arc<dyn ProxyResolver>>,
    direct: Client,
    /// Maps proxy strings to underlying clients to bypass reqwest's lack of per-request proxy support.
    proxied: RwLock<HashMap<String, Client>>,
    /// Identifies the caller to correctly scope PAC proxy rule evaluations.
    caller: Option<String>,
    /// Stores PAC source to compile per-request rather than globally.
    pac_source: RwLock<Option<String>>,
    /// Retains the static configuration to allow fallback if the PAC script fails or changes.
    static_resolver: Arc<StaticResolver>,
}

/// Exposes thread-safe HTTP interactions while abstracting proxy routing complexities.
#[derive(Clone)]
pub struct ProxyClient {
    inner: Arc<ClientState>,
}

impl ProxyClient {
    /// Initializes the HTTP wrapper with base configurations before proxy resolution begins.
    pub fn new(
        static_resolver: Arc<StaticResolver>,
        pac_source: Option<String>,
        caller: Option<String>,
    ) -> ProxyResult<Self> {
        // P-28: redirects are disabled by default. A permitted
        // `https://safe.example.com/` could 302-redirect to
        // `http://169.254.169.254/latest/meta-data/` and bypass the
        // host-range gate; reqwest's default policy follows up to
        // 10 hops automatically. Disable redirects at the client
        // level so every caller inherits the safe default.
        let direct = ClientBuilder::new()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ProxyError::Http(e.to_string()))?;
        let resolver: Arc<dyn ProxyResolver> = static_resolver.clone();
        Ok(Self {
            inner: Arc::new(ClientState {
                resolver: RwLock::new(resolver),
                direct,
                proxied: RwLock::new(HashMap::new()),
                caller,
                pac_source: RwLock::new(pac_source),
                static_resolver,
            }),
        })
    }

    /// Provides an escape hatch to bypass all proxy logic for internal framework calls.
    pub fn raw(&self) -> &Client {
        &self.inner.direct
    }

    /// Applies proxy decision dynamically to construct properly routed HTTP requests.
    pub fn request<U: IntoUrl>(&self, method: Method, url: U) -> ProxyResult<RequestBuilder> {
        let url = url
            .into_url()
            .map_err(|e| ProxyError::InvalidUrl(e.to_string()))?;
        let decision = self.resolve(&url)?;
        let client = self.client_for(decision);
        Ok(client.request(method, url))
    }

    /// Shorthand to simplify GET request creation.
    pub fn get<U: IntoUrl>(&self, url: U) -> ProxyResult<RequestBuilder> {
        self.request(Method::GET, url)
    }

    /// Inlines PAC script compilation on every call to sidestep boa_engine's thread un-safety.
    fn resolve(&self, url: &url::Url) -> ProxyResult<ProxyDecision> {
        // Try explicit configs first.
        let direct = self
            .inner
            .static_resolver
            .resolve_for_url(self.inner.caller.as_deref(), None)?;
        if !direct.is_direct() {
            return Ok(direct);
        }
        // Then PAC, if installed.
        if let Some(source) = self.inner.pac_source.read().clone() {
            let pac = match crate::pac::PacScript::compile(source) {
                Ok(p) => p,
                Err(_) => return Ok(direct),
            };
            let directive = pac.evaluate(url)?;
            return Ok(crate::resolver::parse_pac_directive(&directive));
        }
        Ok(direct)
    }

    /// Retrieves or provisions a connection pool specifically for the targeted proxy route.
    fn client_for(&self, decision: ProxyDecision) -> Client {
        match decision {
            ProxyDecision::Direct => self.inner.direct.clone(),
            ProxyDecision::Proxy(u) => {
                let key = u.as_str().to_string();
                if let Some(c) = self.inner.proxied.read().get(&key) {
                    return c.clone();
                }
                let proxy = match Proxy::all(u.as_str()) {
                    Ok(p) => p,
                    Err(_) => return self.inner.direct.clone(),
                };
                // P-28: see comment in `new()` — disable redirects
                // here too so per-proxy clients inherit the safe
                // default.
                let client = ClientBuilder::new()
                    .timeout(Duration::from_secs(30))
                    .redirect(reqwest::redirect::Policy::none())
                    .proxy(proxy)
                    .build()
                    .unwrap_or_else(|_| self.inner.direct.clone());
                self.inner.proxied.write().insert(key, client.clone());
                client
            }
            ProxyDecision::Chain(mut v) => {
                if let Some(first) = v.drain(..).next() {
                    return self.client_for(ProxyDecision::Proxy(first));
                }
                self.inner.direct.clone()
            }
        }
    }

    /// Exposes proxy rules for diagnostics and debugging.
    pub fn resolver(&self) -> Arc<dyn ProxyResolver> {
        self.inner.resolver.read().clone()
    }

    /// Clones the client state for a specific window scope without duplicating connection pools.
    pub fn with_caller(&self, caller: Option<String>) -> Self {
        Self {
            inner: Arc::new(ClientState {
                resolver: RwLock::new(self.inner.resolver.read().clone()),
                direct: self.inner.direct.clone(),
                proxied: RwLock::new(self.inner.proxied.read().clone()),
                caller,
                pac_source: RwLock::new(self.inner.pac_source.read().clone()),
                static_resolver: self.inner.static_resolver.clone(),
            }),
        }
    }
}

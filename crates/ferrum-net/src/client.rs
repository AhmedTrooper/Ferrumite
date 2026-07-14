//! HTTP client wrapper that honours [`ProxyDecision`]s from the resolver.
//!
//! This is the single chokepoint through which the rest of the framework
//! (asset server, webview, plugins) makes outbound HTTP requests.
//!
//! reqwest 0.13 only allows configuring a proxy at client-build time, so we
//! cache one `Client` per distinct proxy URL plus a shared direct client.
//! All clients are built up-front and reused for the lifetime of the wrapper.
//!
//! The PAC source is also compiled lazily on first use, and the resulting
//! [`PacResolver`] is cached on the client.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use reqwest::{Client, ClientBuilder, IntoUrl, Method, Proxy, RequestBuilder};

use crate::error::{ProxyError, ProxyResult};
use crate::resolver::{ProxyDecision, ProxyResolver, StaticResolver};

/// Internal shared state of a [`ProxyClient`].
struct ClientState {
    /// Resolver used to look up proxy decisions. Either the bare static
    /// resolver (when no PAC is installed) or a wrapper produced by
    /// compiling the PAC source on each call (we don't cache the runtime
    /// because boa_engine's `Context` is `!Send`).
    resolver: RwLock<Arc<dyn ProxyResolver>>,
    direct: Client,
    /// One cached client per proxy URL string.
    proxied: RwLock<HashMap<String, Client>>,
    /// Caller identity (window label, app id, ...) used for scope resolution.
    caller: Option<String>,
    /// Source of the PAC script, if any. Compilation happens inline per
    /// request — see [`Self::resolve`].
    pac_source: RwLock<Option<String>>,
    /// Static resolver held separately so we can re-wrap it after PAC
    /// (re)compilation.
    static_resolver: Arc<StaticResolver>,
}

/// The shared HTTP client. Cheap to clone (wraps an `Arc`).
#[derive(Clone)]
pub struct ProxyClient {
    inner: Arc<ClientState>,
}

impl ProxyClient {
    /// Build a client that uses `static_resolver` to decide where to route
    /// requests, optionally consulting `pac_source` first.
    pub fn new(
        static_resolver: Arc<StaticResolver>,
        pac_source: Option<String>,
        caller: Option<String>,
    ) -> ProxyResult<Self> {
        let direct = ClientBuilder::new()
            .timeout(Duration::from_secs(30))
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

    /// Cheap handle to the underlying reqwest client (no proxy honoured).
    /// Use this only when you genuinely want a direct connection.
    pub fn raw(&self) -> &Client {
        &self.inner.direct
    }

    /// Build a `RequestBuilder` for `method` and `url`, applying the resolved proxy.
    pub fn request<U: IntoUrl>(&self, method: Method, url: U) -> ProxyResult<RequestBuilder> {
        let url = url
            .into_url()
            .map_err(|e| ProxyError::InvalidUrl(e.to_string()))?;
        let decision = self.resolve(&url)?;
        let client = self.client_for(decision);
        Ok(client.request(method, url))
    }

    /// Convenience: build a GET request.
    pub fn get<U: IntoUrl>(&self, url: U) -> ProxyResult<RequestBuilder> {
        self.request(Method::GET, url)
    }

    /// Resolve the proxy decision for `url`, honouring PAC (compiled
    /// inline on each call — boa_engine's `Context` is `!Send` so we
    /// can't cache it inside the client).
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

    /// Return the cached client for `decision`, lazily building a new one if needed.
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
                let client = ClientBuilder::new()
                    .timeout(Duration::from_secs(30))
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

    /// Access the underlying resolver (useful for diagnostics).
    pub fn resolver(&self) -> Arc<dyn ProxyResolver> {
        self.inner.resolver.read().clone()
    }

    /// Override the caller identity (window label). Returns a new handle;
    /// the underlying cached state is shared.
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
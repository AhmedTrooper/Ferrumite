// Defers PAC compilation to client threads because the JavaScript engine is not thread-safe.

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

// Separates thread-safe config storage from thread-local PAC execution environments.
pub struct ProxyRegistry {
    static_resolver: Arc<StaticResolver>,
    pac_source: RwLock<Option<String>>,
    clients: RwLock<HashMap<String, ProxyClient>>,
}

impl ProxyRegistry {
    // Starts with direct routing so network requests don't fail before configuration.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            static_resolver: StaticResolver::new(),
            pac_source: RwLock::new(None),
            clients: RwLock::new(HashMap::new()),
        })
    }

    // Allows runtime proxy updates for the specified scope.
    pub fn install(&self, scope: ProxyScope, config: Option<ProxyConfig>) {
        self.static_resolver.install(scope, config);
    }

    // Stores source text to enable lazy compilation on the consumer thread.
    pub fn install_pac_source(&self, source: Option<String>) {
        *self.pac_source.write() = source;
    }

    // Exposes the raw script so new clients can compile their own JS contexts.
    pub fn pac_source(&self) -> Option<String> {
        self.pac_source.read().clone()
    }

    // Provides access to the static rules for diagnostic inspection.
    pub fn static_resolver(&self) -> &Arc<StaticResolver> {
        &self.static_resolver
    }

    // Parses raw IPC strings into validated URLs to prevent runtime routing failures.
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

    // Caches clients by caller identity to ensure window-specific proxy rules apply correctly.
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

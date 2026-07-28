// Re-export public proxy types to support hierarchical overrides across the framework.

pub mod client;
pub mod config;
pub mod error;
pub mod no_proxy;
pub mod pac;
pub mod registry;
pub mod resolver;
pub mod source;

pub use client::ProxyClient;
pub use config::{ProxyConfig, ProxyScope};
pub use error::{ProxyError, ProxyResult};
pub use no_proxy::NoProxyMatcher;
pub use pac::PacScript;
pub use registry::ProxyRegistry;
pub use resolver::{ProxyDecision, ProxyResolver, StaticResolver, parse_pac_directive};
pub use source::{ProxySource, ProxySourceKind};

// Default is omitted to force explicit initialization since ProxyRegistry requires an Arc for the cached client map.

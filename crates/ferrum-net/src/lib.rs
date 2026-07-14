// Ferrum-net: built-in proxy layer for Ferrumite.
//
// The proxy layer is intentionally flexible — it supports a hierarchy of
// sources (call-based, scoped, global, system, WPAD, PAC) that can be
// overridden at any level. This module is the entry point and re-exports
// the public types that the rest of the framework consumes.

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
pub use resolver::{parse_pac_directive, ProxyDecision, ProxyResolver, StaticResolver};
pub use source::{ProxySource, ProxySourceKind};

// We deliberately do not implement `Default` for `ProxyRegistry` because
// it needs to live inside an `Arc` for the cached client map to work.
// Callers should use `ProxyRegistry::new()` instead.
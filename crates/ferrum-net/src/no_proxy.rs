//! Implements standard NO_PROXY parsing to allow administrators to conditionally bypass proxy routes.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use url::Url;

/// Stores parsed bypass rules to enable fast per-request evaluation against NO_PROXY policies.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct NoProxyMatcher {
    rules: Vec<NoProxyRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum NoProxyRule {
    /// `<local>` — bypass for hostnames without a dot.
    Local,
    /// `*` — bypass everything.
    All,
    /// Literal hostname match (case-insensitive).
    Host(String),
    /// Wildcard match: `*.example.com` matches `api.example.com` but not `example.com`.
    Suffix(String),
    /// Exact IP literal match.
    Ip(IpAddr),
    /// CIDR range match.
    Cidr { addr: IpAddr, prefix: u8 },
}

impl NoProxyMatcher {
    /// Parses comma-separated bypass strings to populate the internal matcher ruleset.
    pub fn parse(list: &str) -> Self {
        let mut rules = Vec::new();
        for raw in list.split(|c: char| c == ',' || c.is_whitespace()) {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            if token == "*" {
                rules.push(NoProxyRule::All);
                continue;
            }
            if token.eq_ignore_ascii_case("<local>") {
                rules.push(NoProxyRule::Local);
                continue;
            }
            if let Some((addr, prefix)) = token.split_once('/') {
                if let (Ok(ip), Ok(p)) = (addr.parse::<IpAddr>(), prefix.parse::<u8>()) {
                    rules.push(NoProxyRule::Cidr {
                        addr: ip,
                        prefix: p,
                    });
                    continue;
                }
            }
            if let Ok(ip) = token.parse::<IpAddr>() {
                rules.push(NoProxyRule::Ip(ip));
                continue;
            }
            if let Some(stripped) = token.strip_prefix("*.") {
                rules.push(NoProxyRule::Suffix(stripped.to_lowercase()));
            } else {
                rules.push(NoProxyRule::Host(token.to_lowercase()));
            }
        }
        Self { rules }
    }

    /// Evaluates URLs against the active rule list to determine if direct network access is required.
    pub fn matches(&self, url: &Url) -> bool {
        let host = match url.host_str() {
            Some(h) => h,
            None => return false,
        };

        for rule in &self.rules {
            match rule {
                NoProxyRule::All => return true,
                NoProxyRule::Local => {
                    if !host.contains('.') {
                        return true;
                    }
                }
                NoProxyRule::Host(h) => {
                    if host.eq_ignore_ascii_case(h) {
                        return true;
                    }
                }
                NoProxyRule::Suffix(suffix) => {
                    let host_lower = host.to_ascii_lowercase();
                    if host_lower.ends_with(suffix) && host_lower.len() > suffix.len() {
                        // Verify the dot boundary to prevent sub-domain spoofing (e.g. evil-example.com).
                        let boundary = host_lower.as_bytes()[host_lower.len() - suffix.len() - 1];
                        if boundary == b'.' {
                            return true;
                        }
                    }
                }
                NoProxyRule::Ip(ip) => {
                    if let Ok(parsed) = host.parse::<IpAddr>() {
                        if &parsed == ip {
                            return true;
                        }
                    }
                }
                NoProxyRule::Cidr { addr, prefix } => {
                    if let Ok(parsed) = host.parse::<IpAddr>() {
                        if in_cidr(parsed, *addr, *prefix) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

fn in_cidr(ip: IpAddr, network: IpAddr, prefix: u8) -> bool {
    match (ip, network) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            if prefix > 32 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            (u32::from(a) & mask) == (u32::from(n) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            if prefix > 128 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            (u128::from(a) & mask) == (u128::from(n) & mask)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wildcards() {
        let m = NoProxyMatcher::parse("*.example.com,api.foo.io,<local>");
        assert!(m.matches(&Url::parse("http://api.example.com").unwrap()));
        assert!(m.matches(&Url::parse("http://api.foo.io").unwrap()));
        assert!(m.matches(&Url::parse("http://intranet").unwrap()));
        assert!(!m.matches(&Url::parse("http://example.com").unwrap()));
        assert!(!m.matches(&Url::parse("http://other.com").unwrap()));
    }

    #[test]
    fn parses_cidr() {
        let m = NoProxyMatcher::parse("10.0.0.0/8");
        assert!(m.matches(&Url::parse("http://10.1.2.3").unwrap()));
        assert!(!m.matches(&Url::parse("http://11.1.2.3").unwrap()));
    }
}

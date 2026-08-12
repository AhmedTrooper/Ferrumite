use crate::host::config::PermissionsConfig;
use crate::host::identifiers;
use ferrum_ipc_protocol::messages::CommandCaller;
use ferrum_ipc_protocol::messages::MessageHeader;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;

/// High-performance capability verification matrix sitting securely inside the Main process boundary.
pub struct CentralizedCapabilityEnforcer {
    // Maps active cryptographic plugin tokens directly to their authorized capability bitmasks
    token_permission_matrix: Arc<RwLock<HashMap<u64, u64>>>,
    // Holds the centralized capability configuration rules loaded from ferrum.config.json
    config: std::sync::RwLock<PermissionsConfig>,
}

impl CentralizedCapabilityEnforcer {
    /// Instantiates a brand-new, isolated authorization coordinator.
    pub fn new(config: PermissionsConfig) -> Self {
        Self {
            token_permission_matrix: Arc::new(RwLock::new(HashMap::new())),
            config: std::sync::RwLock::new(config),
        }
    }

    /// Dynamically updates the active permission rules in the enforcer matrix from disk.
    /// P-19: re-runs the catalogue validator before swapping. Unknown
    /// identifiers never enter the live matrix — the call logs and
    /// returns without mutating state.
    pub fn update_rules(&self, new_config: PermissionsConfig) {
        if let Err(unknown) = identifiers::validate(&new_config) {
            tracing::warn!(error = %unknown, "Refusing dynamic rule reload — keeping previous matrix active");
            return;
        }
        if let Ok(mut config) = self.config.write() {
            *config = new_config;
            tracing::info!("Dynamically updated capability permissions matrix from disk");
        }
    }

    /// Registers a newly initialized, cryptographically signed plugin token with its approved manifest permissions.
    pub fn register_plugin_token(&self, validation_token: u64, assigned_capabilities_mask: u64) {
        let mut matrix = self.token_permission_matrix.write();
        matrix.insert(validation_token, assigned_capabilities_mask);
    }

    /// Revokes an authorization token instantly if a plugin crashes or is purged from memory.
    pub fn revoke_plugin_token(&self, validation_token: u64) {
        let mut matrix = self.token_permission_matrix.write();
        matrix.remove(&validation_token);
    }

    /// Strictly scrutinizes an incoming packet header against our runtime capability matrix mapping.
    /// This is the primary gatekeeper blocking unauthorized privilege escalation attempts.
    /// Synchronous so wasmtime host calls can invoke it without `block_on` (which would panic when
    /// the plugin worker thread is itself a tokio worker — see P-27 in architecture.md).
    pub fn verify_action_privilege(
        &self,
        header: &MessageHeader,
        required_capability_bit: u64,
    ) -> bool {
        let matrix = self.token_permission_matrix.read();

        // 1. Locate the token provided in the zero-copy packet header
        let allowed_mask = match matrix.get(&header.token) {
            Some(mask) => *mask,
            None => return false, // Token completely unrecognized or expired -> Instant Reject
        };

        // 2. Execute a bitwise AND pass to confirm the exact permission bit is enabled
        (allowed_mask & required_capability_bit) == required_capability_bit
    }

    /// Dynamically scrutinizes a path request against the parsed allow/deny permission rules.
    pub fn verify_path_permission(&self, identifier: &str, target_path: &str) -> bool {
        let config = self.config.read().unwrap();
        let rules = &config.rules;

        // 1. Locate the rules matching this identifier (e.g., "fs:read")
        let rule = match rules.iter().find(|r| r.identifier == identifier) {
            Some(r) => r,
            None => return false, // No rule matched -> Default Deny
        };

        let target_path_normalized = expand_variables(target_path);

        // 2. Check explicitly blocked boundaries first (Deny always overrides Allow)
        for deny_scope in &rule.deny {
            match deny_scope {
                crate::host::config::PermissionScope::Simple(pattern) => {
                    let pattern_normalized = expand_variables(pattern);
                    if match_wildcard(&pattern_normalized, &target_path_normalized) {
                        tracing::warn!(
                            denied = %redact_path(target_path),
                            pattern = %pattern,
                            "Path explicitly blocked by deny pattern"
                        );
                        tracing::debug!(full_path = %target_path, pattern = %pattern, "Path denied (full)");
                        return false;
                    }
                }
                crate::host::config::PermissionScope::Detailed(map) => {
                    if let Some(pattern_val) = map.get("path")
                        && let Some(pattern) = pattern_val.as_str()
                    {
                        let pattern_normalized = expand_variables(pattern);
                        if match_wildcard(&pattern_normalized, &target_path_normalized) {
                            tracing::warn!(
                                denied = %redact_path(target_path),
                                pattern = %pattern,
                                "Path explicitly blocked by deny pattern"
                            );
                            tracing::debug!(full_path = %target_path, pattern = %pattern, "Path denied (full)");
                            return false;
                        }
                    }
                }
            }
        }

        // 3. Check allowed boundaries
        for allow_scope in &rule.allow {
            match allow_scope {
                crate::host::config::PermissionScope::Simple(pattern) => {
                    let pattern_normalized = expand_variables(pattern);
                    if match_wildcard(&pattern_normalized, &target_path_normalized) {
                        return true; // Authorized!
                    }
                }
                crate::host::config::PermissionScope::Detailed(map) => {
                    if let Some(pattern_val) = map.get("path")
                        && let Some(pattern) = pattern_val.as_str()
                    {
                        let pattern_normalized = expand_variables(pattern);
                        if match_wildcard(&pattern_normalized, &target_path_normalized) {
                            return true; // Authorized!
                        }
                    }
                }
            }
        }

        false // Default Deny
    }

    /// Dynamically scrutinizes a network fetch request against the parsed allow/deny permission rules.
    pub fn verify_network_permission(
        &self,
        identifier: &str,
        target_url: &str,
        method: &str,
    ) -> bool {
        let config = self.config.read().unwrap();
        let rules = &config.rules;

        // 1. Locate the rules matching this identifier (e.g., "network:fetch")
        let rule = match rules.iter().find(|r| r.identifier == identifier) {
            Some(r) => r,
            None => return false, // Default Deny
        };

        // Normalize target URL and method
        let target_url_normalized = target_url.trim().to_lowercase();
        let method_normalized = method.trim().to_uppercase();

        // 2. Check explicitly blocked boundaries first (Deny always overrides Allow)
        for deny_scope in &rule.deny {
            match deny_scope {
                crate::host::config::PermissionScope::Simple(pattern) => {
                    let pattern_normalized = pattern.trim().to_lowercase();
                    if match_wildcard(&pattern_normalized, &target_url_normalized) {
                        tracing::warn!(
                            denied = %redact_url(target_url),
                            pattern = %pattern,
                            "Network fetch explicitly blocked by deny pattern"
                        );
                        tracing::debug!(full_url = %target_url, pattern = %pattern, "Network denied (full)");
                        return false;
                    }
                }
                crate::host::config::PermissionScope::Detailed(map) => {
                    if let Some(url_val) = map.get("url")
                        && let Some(pattern) = url_val.as_str()
                    {
                        let pattern_normalized = pattern.trim().to_lowercase();
                        if match_wildcard(&pattern_normalized, &target_url_normalized) {
                            // If methods constraint is defined, check if this method matches
                            if let Some(methods_val) = map.get("methods") {
                                if let Some(methods) = methods_val.as_array() {
                                    let matches_method = methods.iter().any(|m| {
                                        m.as_str()
                                            .map(|s| s.trim().to_uppercase() == method_normalized)
                                            .unwrap_or(false)
                                    });
                                    if matches_method {
                                        tracing::warn!(
                                            denied = %redact_url(target_url),
                                            method = %method,
                                            pattern = %pattern,
                                            "Network fetch explicitly blocked by detailed deny rules"
                                        );
                                        tracing::debug!(full_url = %target_url, method = %method, pattern = %pattern, "Network denied (full)");
                                        return false;
                                    }
                                }
                            } else {
                                // No specific methods defined -> blocks all methods for this URL
                                tracing::warn!(
                                    denied = %redact_url(target_url),
                                    pattern = %pattern,
                                    "Network fetch explicitly blocked by detailed deny rules"
                                );
                                tracing::debug!(full_url = %target_url, pattern = %pattern, "Network denied (full)");
                                return false;
                            }
                        }
                    }
                }
            }
        }

        // 3. Check allowed boundaries
        for allow_scope in &rule.allow {
            match allow_scope {
                crate::host::config::PermissionScope::Simple(pattern) => {
                    let pattern_normalized = pattern.trim().to_lowercase();
                    if match_wildcard(&pattern_normalized, &target_url_normalized) {
                        return true; // Match found (methods are unrestricted)
                    }
                }
                crate::host::config::PermissionScope::Detailed(map) => {
                    if let Some(url_val) = map.get("url")
                        && let Some(pattern) = url_val.as_str()
                    {
                        let pattern_normalized = pattern.trim().to_lowercase();
                        if match_wildcard(&pattern_normalized, &target_url_normalized) {
                            // Check if specific methods are allowed
                            if let Some(methods_val) = map.get("methods") {
                                if let Some(methods) = methods_val.as_array() {
                                    let matches_method = methods.iter().any(|m| {
                                        m.as_str()
                                            .map(|s| s.trim().to_uppercase() == method_normalized)
                                            .unwrap_or(false)
                                    });
                                    if matches_method {
                                        return true; // Authorized!
                                    }
                                }
                            } else {
                                return true; // No methods restriction -> Authorized for all methods!
                            }
                        }
                    }
                }
            }
        }

        false // Default Deny
    }

    /// Checks if a generic permission identifier is explicitly authorized in rules (or if "window:all" is enabled for window commands)
    pub fn verify_generic_permission(&self, identifier: &str) -> bool {
        let config = self.config.read().unwrap();
        let rules = &config.rules;
        rules
            .iter()
            .any(|r| r.identifier == identifier || r.identifier == "window:all")
    }

    /// Restrict an otherwise granted application capability to trusted
    /// WebView caller metadata. Bindings do not grant identifiers themselves;
    /// command handlers still enforce the corresponding permission rule.
    pub fn verify_caller_permission(&self, identifier: &str, caller: &CommandCaller) -> bool {
        let config = self.config.read().unwrap();
        let bindings: Vec<_> = config
            .bindings
            .iter()
            .filter(|binding| {
                binding.identifier == identifier
                    || (identifier.starts_with("window:") && binding.identifier == "window:all")
            })
            .collect();
        if bindings.is_empty() {
            return true;
        }
        if bindings.iter().any(|binding| {
            matches_any(&binding.deny_windows, &caller.window_label)
                || matches_any(&binding.deny_origins, &caller.document_origin)
        }) {
            return false;
        }
        bindings.iter().any(|binding| {
            (binding.windows.is_empty() || matches_any(&binding.windows, &caller.window_label))
                && (binding.origins.is_empty()
                    || matches_any(&binding.origins, &caller.document_origin))
        })
    }
}

fn matches_any(patterns: &[String], value: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| crate::glob::glob_match(pattern, value))
}

/// Helper function to expand wildcards like "/tmp/ferrumite/*" or "*.github.com"
fn match_wildcard(pattern: &str, target: &str) -> bool {
    crate::glob::glob_match(pattern, target)
}

/// Expands capability variables like `$APP_DATA` or `$DOWNLOAD` in
/// permission scopes and requested paths.
///
/// `$APP_DATA` resolves through [`crate::window_state::app_data_dir()`]
/// — the canonical OS-specific data directory the rest of the
/// framework (window-state persistence, plugin data dirs) already
/// uses. Rules and requests therefore track real storage on Linux
/// (`$XDG_DATA_HOME` aware), macOS (`Library/Application Support`),
/// and Windows (`%APPDATA%`) alike, and honor the `FERRUM_APP_DATA`
/// override everywhere. `$DOWNLOAD` resolves to the platform's
/// standard download folder.
pub fn expand_variables(path: &str) -> String {
    let mut res = path.to_string();
    if res.contains("$APP_DATA") {
        let app_data = crate::window_state::app_data_dir();
        res = res.replace("$APP_DATA", &app_data.to_string_lossy());
    }
    if res.contains("$DOWNLOAD") {
        let download_dir = default_download_dir();
        res = res.replace("$DOWNLOAD", &download_dir.to_string_lossy());
    }
    res
}

/// Standard download folder per OS: `%USERPROFILE%\Downloads` on
/// Windows, `$HOME/Downloads` elsewhere, falling back to the current
/// directory when neither environment variable is available.
fn default_download_dir() -> std::path::PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.is_empty()
        {
            return std::path::PathBuf::from(profile).join("Downloads");
        }
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return std::path::PathBuf::from(home).join("Downloads");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .join("Downloads")
}

fn redact_path(path: &str) -> String {
    // P-24: never log full paths at warn level — emit only the basename
    // so logs remain useful for debugging pattern mismatches without
    // leaking sensitive directory structures (e.g. /home/alice/secret/...).
    // Full path is emitted at debug level only.
    let basename = std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "***".to_string());
    if basename == "***" || basename.is_empty() {
        "***".to_string()
    } else {
        format!("***/{basename}")
    }
}

fn redact_url(url: &str) -> String {
    // P-24: log only host for blocked fetches at warn level; full URL
    // with path/query goes to debug. Host is enough to audit deny patterns
    // without leaking tokens in query strings.
    if let Ok(parsed) = url::Url::parse(url)
        && let Some(host) = parsed.host_str()
    {
        return host.to_string();
    }
    // Fallback: truncate to first 24 chars + ellipsis so we never emit full URL at warn
    if url.len() > 24 {
        format!("{}...", &url[..24])
    } else {
        "***".to_string()
    }
}

impl Default for CentralizedCapabilityEnforcer {
    fn default() -> Self {
        Self::new(PermissionsConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::config::{CallerCapabilityBinding, PermissionRule, PermissionScope};
    use ferrum_ipc_protocol::messages::MessageType;

    #[tokio::test]
    async fn test_strict_capability_authorization_matrix_filtering() {
        let enforcer = CentralizedCapabilityEnforcer::new(PermissionsConfig::default());

        let secure_token = 0xDEADC0DE90ABCDEF;
        let mock_fs_read_bit = 1 << 0;
        let mock_network_bit = 1 << 2;

        // Register a plugin that only has authorized access to File System Read
        enforcer.register_plugin_token(secure_token, mock_fs_read_bit);

        // Construct an incoming packet tracking a mock command request
        let valid_header = MessageHeader::new(MessageType::InvokeCommand, 1, 42, secure_token, 512);

        // 1. Confirm that approved capability checks succeed cleanly
        let fs_check = enforcer.verify_action_privilege(&valid_header, mock_fs_read_bit);
        assert!(fs_check);

        // 2. Confirm that unassigned capabilities are explicitly blocked from executing
        let network_check = enforcer.verify_action_privilege(&valid_header, mock_network_bit);
        assert!(!network_check);

        // 3. Confirm that requests packing a completely fabricated or fake token fail instantly
        let bad_header = MessageHeader::new(
            MessageType::InvokeCommand,
            2,
            42,
            0xFAFEFAFEFAFEFAFE, // Forged token value
            512,
        );
        let forgery_check = enforcer.verify_action_privilege(&bad_header, mock_fs_read_bit);
        assert!(!forgery_check);
    }

    #[test]
    fn caller_bindings_restrict_capabilities_by_window_and_origin() {
        let enforcer = CentralizedCapabilityEnforcer::new(PermissionsConfig {
            rules: vec![],
            bindings: vec![CallerCapabilityBinding {
                identifier: "process:spawn".to_string(),
                windows: vec!["main".to_string()],
                origins: vec!["ferrum://app/**".to_string()],
                deny_windows: vec![],
                deny_origins: vec![],
            }],
        });
        let allowed = CommandCaller {
            window_label: "main".to_string(),
            document_origin: "ferrum://app/index.html".to_string(),
        };
        let wrong_window = CommandCaller {
            window_label: "settings".to_string(),
            document_origin: allowed.document_origin.clone(),
        };
        assert!(enforcer.verify_caller_permission("process:spawn", &allowed));
        assert!(!enforcer.verify_caller_permission("process:spawn", &wrong_window));
        assert!(enforcer.verify_caller_permission("process:list", &wrong_window));
    }

    #[test]
    fn caller_binding_denials_override_broad_grants() {
        let enforcer = CentralizedCapabilityEnforcer::new(PermissionsConfig {
            rules: vec![],
            bindings: vec![
                CallerCapabilityBinding {
                    identifier: "window:all".to_string(),
                    windows: vec!["*".to_string()],
                    origins: vec![],
                    deny_windows: vec![],
                    deny_origins: vec![],
                },
                CallerCapabilityBinding {
                    identifier: "window:all".to_string(),
                    windows: vec![],
                    origins: vec![],
                    deny_windows: vec!["untrusted-*".to_string()],
                    deny_origins: vec!["https://untrusted.example/**".to_string()],
                },
            ],
        });
        let denied = CommandCaller {
            window_label: "untrusted-preview".to_string(),
            document_origin: "ferrum://app/index.html".to_string(),
        };
        let allowed = CommandCaller {
            window_label: "main".to_string(),
            document_origin: "ferrum://app/index.html".to_string(),
        };
        assert!(!enforcer.verify_caller_permission("window:close", &denied));
        assert!(enforcer.verify_caller_permission("window:close", &allowed));
    }

    #[test]
    fn test_dynamic_path_permission_verification() {
        let rules = vec![PermissionRule {
            identifier: "fs:read".to_string(),
            allow: vec![
                PermissionScope::Simple("$APP_DATA/**".to_string()),
                PermissionScope::Simple("/tmp/ferrumite/*".to_string()),
            ],
            deny: vec![PermissionScope::Simple("$APP_DATA/secret.key".to_string())],
        }];
        let config = PermissionsConfig {
            rules,
            bindings: vec![],
        };
        let enforcer = CentralizedCapabilityEnforcer::new(config);

        // 1. Authorized simple wildcard match
        assert!(enforcer.verify_path_permission("fs:read", "/tmp/ferrumite/test.txt"));

        // 2. Unauthorized path (outside permitted rules)
        assert!(!enforcer.verify_path_permission("fs:read", "/etc/passwd"));

        // 3. Explicitly denied path (denial overrides allowed wildcard).
        // Targets derive from the same canonical data directory the
        // rules expand through, so the assertions hold on every OS.
        let app_data = crate::window_state::app_data_dir()
            .to_string_lossy()
            .into_owned();
        let secret_key_path = format!("{app_data}/secret.key");
        assert!(!enforcer.verify_path_permission("fs:read", &secret_key_path));

        // 4. Allowed path inside app data folder
        let safe_app_data_path = format!("{app_data}/docs/index.html");
        assert!(enforcer.verify_path_permission("fs:read", &safe_app_data_path));
    }

    #[test]
    fn expand_variables_tracks_the_platform_app_data_dir() {
        let app_data = crate::window_state::app_data_dir()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            expand_variables("$APP_DATA/config.json"),
            format!("{app_data}/config.json")
        );
        assert_eq!(
            expand_variables("$APP_DATA/a:$APP_DATA/b"),
            format!("{app_data}/a:{app_data}/b")
        );
        assert_eq!(expand_variables("/plain/path"), "/plain/path");
    }

    #[test]
    fn expand_variables_resolves_download_dir_per_platform() {
        let expanded = expand_variables("$DOWNLOAD/report.pdf");
        assert!(
            expanded.ends_with("Downloads/report.pdf"),
            "unexpected download expansion: {expanded}"
        );
        assert!(
            !expanded.contains('$'),
            "variable left unexpanded: {expanded}"
        );
    }

    #[test]
    fn expand_variables_follows_the_ferrum_app_data_override() {
        static ENV_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        let _guard = ENV_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap();
        let previous = std::env::var("FERRUM_APP_DATA").ok();
        // SAFETY: process-wide env mutation is serialised by ENV_LOCK;
        // every assertion in this test derives from the same resolver,
        // so sibling tests racing on the read side stay self-consistent.
        unsafe { std::env::set_var("FERRUM_APP_DATA", "/custom/ferrumite-data") };
        let expanded = expand_variables("$APP_DATA/state.json");
        // SAFETY: same lock guards the restore.
        unsafe {
            match previous {
                Some(value) => std::env::set_var("FERRUM_APP_DATA", value),
                None => std::env::remove_var("FERRUM_APP_DATA"),
            }
        }
        drop(_guard);
        assert_eq!(expanded, "/custom/ferrumite-data/state.json");
    }

    #[test]
    fn test_dynamic_network_permission_verification() {
        let rules = vec![PermissionRule {
            identifier: "network:fetch".to_string(),
            allow: vec![
                PermissionScope::Simple("https://*.github.com".to_string()),
                PermissionScope::Detailed({
                    let mut map = HashMap::new();
                    map.insert(
                        "url".to_string(),
                        serde_json::json!("https://api.ferrumite.dev"),
                    );
                    map.insert(
                        "methods".to_string(),
                        serde_json::json!(vec!["GET", "POST"]),
                    );
                    map
                }),
            ],
            deny: vec![PermissionScope::Simple(
                "https://bad.github.com".to_string(),
            )],
        }];
        let config = PermissionsConfig {
            rules,
            bindings: vec![],
        };
        let enforcer = CentralizedCapabilityEnforcer::new(config);

        // 1. Authorized simple wildcard domain (methods unrestricted)
        assert!(enforcer.verify_network_permission(
            "network:fetch",
            "https://api.github.com",
            "GET"
        ));
        assert!(enforcer.verify_network_permission(
            "network:fetch",
            "https://assets.github.com",
            "DELETE"
        ));

        // 2. Explicitly denied wildcard override (Deny takes precedence)
        assert!(!enforcer.verify_network_permission(
            "network:fetch",
            "https://bad.github.com",
            "GET"
        ));

        // 3. Detailed authorized URL with valid method
        assert!(enforcer.verify_network_permission(
            "network:fetch",
            "https://api.ferrumite.dev",
            "GET"
        ));
        assert!(enforcer.verify_network_permission(
            "network:fetch",
            "https://api.ferrumite.dev",
            "POST"
        ));

        // 4. Detailed authorized URL with invalid method (Default Denied)
        assert!(!enforcer.verify_network_permission(
            "network:fetch",
            "https://api.ferrumite.dev",
            "DELETE"
        ));

        // 5. Completely unauthorized URL (Default Denied)
        assert!(!enforcer.verify_network_permission("network:fetch", "https://google.com", "GET"));
    }

    #[test]
    fn test_generic_permission_verification() {
        let rules = vec![
            PermissionRule {
                identifier: "window:drag".to_string(),
                allow: vec![],
                deny: vec![],
            },
            PermissionRule {
                identifier: "window:all".to_string(),
                allow: vec![],
                deny: vec![],
            },
        ];
        let config = PermissionsConfig {
            rules,
            bindings: vec![],
        };
        let enforcer = CentralizedCapabilityEnforcer::new(config);

        // 1. Authorized simple generic command
        assert!(enforcer.verify_generic_permission("window:drag"));

        // 2. Authorized via window:all wildcard rule
        assert!(enforcer.verify_generic_permission("window:close"));
        assert!(enforcer.verify_generic_permission("window:minimize"));

        // 3. Unauthorized since rules don't match and it's not a window operation
        let empty_enforcer = CentralizedCapabilityEnforcer::new(PermissionsConfig::default());
        assert!(!empty_enforcer.verify_generic_permission("window:drag"));
    }

    // ─────────────────────────────────────────────────────────────────
    // P-37 — fine-grained per-plugin permission enforcement.
    //
    // These tests exercise the deny-by-default + scoped allow/deny
    // guarantees that the per-worker enforcer relies on. They are
    // intentionally written against a `PermissionsConfig` built
    // from a *plugin manifest only* (no app-level rules) — which is
    // exactly what `PluginInstanceConfig::manifest_as_permissions_config`
    // returns in production.
    // ─────────────────────────────────────────────────────────────────

    fn plugin_manifest(allow: Vec<&str>, deny: Vec<&str>) -> PermissionsConfig {
        PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "fs:read".to_string(),
                allow: allow
                    .into_iter()
                    .map(|s| PermissionScope::Simple(s.to_string()))
                    .collect(),
                deny: deny
                    .into_iter()
                    .map(|s| PermissionScope::Simple(s.to_string()))
                    .collect(),
            }],
            bindings: vec![],
        }
    }

    #[test]
    fn plugin_default_deny_when_manifest_is_empty() {
        // Empty manifest = no rules at all. Every fs:read must be
        // denied, regardless of path. This is the secure default.
        let enforcer = CentralizedCapabilityEnforcer::new(PermissionsConfig::default());
        assert!(!enforcer.verify_path_permission("fs:read", "/etc/passwd"));
        assert!(!enforcer.verify_path_permission("fs:read", "/tmp/anything"));
        assert!(!enforcer.verify_path_permission("fs:read", "/"));
    }

    #[test]
    fn plugin_allow_scope_grants_access() {
        let enforcer = CentralizedCapabilityEnforcer::new(plugin_manifest(
            vec!["/tmp/ferrumite-plugin/**"],
            vec![],
        ));
        assert!(enforcer.verify_path_permission("fs:read", "/tmp/ferrumite-plugin/data.txt"));
        assert!(enforcer.verify_path_permission("fs:read", "/tmp/ferrumite-plugin/sub/dir/x"));
    }

    #[test]
    fn plugin_outside_allow_scope_is_denied() {
        let enforcer = CentralizedCapabilityEnforcer::new(plugin_manifest(
            vec!["/tmp/ferrumite-plugin/**"],
            vec![],
        ));
        // Outside the allowed scope — denied, even if the path is
        // something a user might normally consider safe.
        assert!(!enforcer.verify_path_permission("fs:read", "/etc/passwd"));
        assert!(!enforcer.verify_path_permission("fs:read", "/home/user/.ssh/id_rsa"));
        assert!(!enforcer.verify_path_permission("fs:read", "/tmp/other-plugin/data"));
    }

    #[test]
    fn plugin_deny_overrides_allow() {
        // Even if the path matches an allow rule, an explicit deny
        // rule wins. This is the Tauri-style "deny takes precedence"
        // guarantee — the safest invariant for plugin manifests.
        let enforcer = CentralizedCapabilityEnforcer::new(plugin_manifest(
            vec!["/tmp/ferrumite-plugin/**"],
            vec!["/tmp/ferrumite-plugin/secret.key"],
        ));
        assert!(enforcer.verify_path_permission("fs:read", "/tmp/ferrumite-plugin/data.txt"));
        assert!(!enforcer.verify_path_permission("fs:read", "/tmp/ferrumite-plugin/secret.key"));
    }

    #[test]
    fn plugin_unknown_identifier_is_denied() {
        // A plugin manifest that only declares `fs:read` must NOT
        // accidentally grant `fs:write` or `network:fetch` access.
        let enforcer = CentralizedCapabilityEnforcer::new(plugin_manifest(
            vec!["/tmp/ferrumite-plugin/**"],
            vec![],
        ));
        // fs:write path check is identifier-scoped — no rule for it,
        // so default deny.
        assert!(!enforcer.verify_path_permission("fs:write", "/tmp/ferrumite-plugin/data.txt"));
        // Network: completely missing, denied.
        assert!(!enforcer.verify_network_permission(
            "network:fetch",
            "https://api.ferrumite.dev",
            "GET"
        ));
    }

    #[test]
    fn plugin_network_manifest_is_scoped() {
        // Verify a network manifest can constrain to a single host +
        // method list.
        let cfg = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "network:fetch".to_string(),
                allow: vec![PermissionScope::Detailed({
                    let mut m = HashMap::new();
                    m.insert(
                        "url".to_string(),
                        serde_json::json!("https://api.ferrumite.dev"),
                    );
                    m.insert("methods".to_string(), serde_json::json!(vec!["GET"]));
                    m
                })],
                deny: vec![],
            }],
            bindings: vec![],
        };
        let enforcer = CentralizedCapabilityEnforcer::new(cfg);
        assert!(enforcer.verify_network_permission(
            "network:fetch",
            "https://api.ferrumite.dev",
            "GET"
        ));
        assert!(!enforcer.verify_network_permission(
            "network:fetch",
            "https://api.ferrumite.dev",
            "POST"
        ));
        assert!(!enforcer.verify_network_permission(
            "network:fetch",
            "https://other.example.com",
            "GET"
        ));
    }

    /// P-19: `update_rules` with an unknown identifier must NOT
    /// touch the live matrix. This is the dynamic-reload equivalent
    /// of the boot-time `FerrumConfig::load` validator. The matrix
    /// keeps the previous known rules active.
    #[test]
    fn update_rules_rejects_unknown_identifier() {
        // Seed the matrix with a known identifier so we can prove
        // it survived the rejected update.
        let initial = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "fs:read".to_string(),
                allow: vec![PermissionScope::Simple("/tmp/**".to_string())],
                deny: vec![],
            }],
            bindings: vec![],
        };
        let enforcer = CentralizedCapabilityEnforcer::new(initial.clone());
        assert!(enforcer.verify_path_permission("fs:read", "/tmp/x"));

        // Try to swap in a config containing an unknown identifier.
        let bad = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "bogus:ident".to_string(),
                allow: vec![],
                deny: vec![],
            }],
            bindings: vec![],
        };
        enforcer.update_rules(bad);

        // Original rule still honours the same path — the matrix
        // was NOT mutated by the rejected update.
        assert!(enforcer.verify_path_permission("fs:read", "/tmp/x"));
    }
}

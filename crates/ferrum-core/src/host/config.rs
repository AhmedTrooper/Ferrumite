use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperRestartConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    #[serde(default = "default_backoff_ms")]
    pub backoff_ms: u64,
    #[serde(default = "default_watchdog_interval_ms")]
    pub watchdog_interval_ms: u64,
    #[serde(default = "default_watchdog_timeout_ms")]
    pub watchdog_timeout_ms: u64,
}

impl HelperRestartConfig {
    /// Clamp to production-safe bounds (P-21: never infinite restart).
    pub fn normalized(&self) -> Self {
        let mut c = self.clone();
        c.max_attempts = c.max_attempts.clamp(1, 20);
        c.backoff_ms = c.backoff_ms.clamp(100, 30_000);
        c.watchdog_interval_ms = c.watchdog_interval_ms.clamp(100, 60_000);
        c.watchdog_timeout_ms = c
            .watchdog_timeout_ms
            .max(c.watchdog_interval_ms)
            .clamp(100, 120_000);
        c
    }
}

impl Default for HelperRestartConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_attempts: 5,
            backoff_ms: 1000,
            watchdog_interval_ms: 5_000,
            watchdog_timeout_ms: 15_000,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_max_attempts() -> u32 {
    5
}
fn default_backoff_ms() -> u64 {
    1000
}
fn default_watchdog_interval_ms() -> u64 {
    5_000
}
fn default_watchdog_timeout_ms() -> u64 {
    15_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_app_name")]
    pub name: String,
    #[serde(default = "default_app_version")]
    pub version: String,
    #[serde(default)]
    pub helper_restart: HelperRestartConfig,
}

fn default_app_name() -> String {
    "Ferrumite App".to_string()
}
fn default_app_version() -> String {
    "0.1.0".to_string()
}

fn default_serve_dir() -> String {
    "ui/".to_string()
}

/// Framework-level asset serving configuration.
/// Controls how Ferrumite serves HTML/CSS/JS assets to all WebView windows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildConfig {
    /// Directory to serve as static assets (default: "ui/").
    /// For React/Solid/Svelte: point this to your `dist/` build output.
    #[serde(default = "default_serve_dir")]
    pub serve_dir: String,
    /// If set, Ferrumite skips starting its own server and proxies all
    /// WebView windows directly to this URL (e.g. Vite HMR dev server).
    #[serde(default)]
    pub dev_server: Option<String>,
    /// Optional production asset transport. Set to `"ferrum"` to
    /// load bundle assets through Servo's native protocol registry
    /// instead of the localhost HTTP asset server.
    ///
    /// P-15: defaults to `Some("ferrum")` in production. The framework
    /// treats `"ferrum"` as the canonical production protocol — it
    /// never opens a localhost port, never exposes a token, and is
    /// served straight from disk by Servo's protocol registry.
    /// Set this to `Some("http")` to opt back into the legacy
    /// localhost-HTTP asset server, or to `None` for the historical
    /// behaviour where `app.rs` makes the same decision based on
    /// `dev_server` presence. The dev workflow (`dev_server` set or
    /// `FERRUM_DEV=1`) keeps using the HTTP path regardless.
    #[serde(default = "default_asset_protocol")]
    pub asset_protocol: Option<String>,
}

/// P-15: production default for `BuildConfig::asset_protocol`. The
/// string `"ferrum"` enables Servo's native `ferrum://` protocol
/// handler instead of opening a localhost HTTP port. Returning
/// `Some("ferrum")` is the framework's documented production default.
fn default_asset_protocol() -> Option<String> {
    Some("ferrum".to_string())
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            serve_dir: default_serve_dir(),
            dev_server: None,
            asset_protocol: default_asset_protocol(),
        }
    }
}

// `WindowConfig` is defined in `ferrum_ipc_protocol::messages` so it can
// be serialized across the process boundary. We re-export it here for
// backwards compatibility with anything that imports it from
// `ferrum_core::host::config`.
pub use ferrum_ipc_protocol::messages::WindowConfig;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum PermissionScope {
    Simple(String),
    Detailed(HashMap<String, serde_json::Value>),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PermissionRule {
    pub identifier: String,
    #[serde(default)]
    pub allow: Vec<PermissionScope>,
    #[serde(default)]
    pub deny: Vec<PermissionScope>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PermissionsConfig {
    #[serde(default)]
    pub rules: Vec<PermissionRule>,
    /// Optional caller bindings for JS-originated commands. When at least one
    /// binding exists for an identifier, its global permission rule is usable
    /// only by matching WebView callers. Deny selectors take precedence across
    /// all bindings for that identifier.
    #[serde(default)]
    pub bindings: Vec<CallerCapabilityBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallerCapabilityBinding {
    pub identifier: String,
    #[serde(default)]
    pub windows: Vec<String>,
    #[serde(default)]
    pub origins: Vec<String>,
    #[serde(default)]
    pub deny_windows: Vec<String>,
    #[serde(default)]
    pub deny_origins: Vec<String>,
}

/// P-21: hard-isolated WASM plugin instances declared in
/// `ferrum.config.json`. Each entry maps a stable string id to the
/// on-disk path of a `wasm32-wasip1` artifact plus the capability
/// identifiers the plugin should be granted when it boots. The
/// framework spawns a `ferrum-helper --type=plugin-broker` to
/// supervise instances when `instances` is non-empty.
///
/// ```json
/// "plugins": {
///   "instances": [
///     {
///       "id": "ferrum-plugin-fs",
///       "path": "plugins/ferrum-plugin-fs/target/wasm32-wasip1/release/ferrum_plugin_fs.wasm",
///       "permissions": ["fs:read", "event:emit"]
///     }
///   ]
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginsConfig {
    #[serde(default)]
    pub instances: Vec<PluginInstanceConfig>,
    /// Whether to treat missing plugin WASM files as fatal errors during boot.
    #[serde(default = "default_true")]
    pub strict: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInstanceConfig {
    pub id: String,
    pub path: String,
    /// P-37: per-plugin permissions manifest.
    ///
    /// Each entry pins exactly one capability identifier (e.g.
    /// `"fs:read"`, `"network:fetch"`) together with the
    /// `allow`/`deny` scope lists (re-using [`PermissionScope`]) that
    /// gate the plugin's access to that capability. A plugin has zero
    /// implicit capabilities: identifiers missing from this list are
    /// default-denied by the per-worker enforcer.
    ///
    /// Backwards-compatible deserialisation: a flat
    /// `permissions: ["fs:read"]` string list is upgraded to a
    /// `PluginPermissionSpec { identifier, allow: [], deny: [] }`
    /// entry at load time, preserving the previous behaviour
    /// (identifier-only, no path/url scoping). New projects should
    /// prefer the structured `manifest` form for fine-grained
    /// allow/deny control.
    #[serde(default)]
    pub permissions: Vec<PluginPermissionSpec>,
}

/// P-37: fine-grained per-plugin permission rule. The `identifier`
/// pins the capability (e.g. `"fs:read"`, `"network:fetch"`).
/// `allow`/`deny` constrain the *values* (paths, URL+method tuples)
/// the plugin may pass to that capability. Deny rules win.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginPermissionSpec {
    pub identifier: String,
    #[serde(default)]
    pub allow: Vec<PermissionScope>,
    #[serde(default)]
    pub deny: Vec<PermissionScope>,
}

impl PluginInstanceConfig {
    /// Build a [`PermissionsConfig`] from this instance's structured
    /// `permissions` manifest. The result has *only* the rules
    /// declared here — no implicit inheritance from the app-level
    /// `permissions.rules`. The plugin worker uses this as the
    /// authoritative rule set for its in-process enforcer.
    pub fn manifest_as_permissions_config(&self) -> PermissionsConfig {
        PermissionsConfig {
            rules: self
                .permissions
                .iter()
                .map(|spec| PermissionRule {
                    identifier: spec.identifier.clone(),
                    allow: spec.allow.clone(),
                    deny: spec.deny.clone(),
                })
                .collect(),
            bindings: Vec::new(),
        }
    }

    /// Compute the token bitmask from this instance's declared
    /// identifiers (no value scopes — those live in the
    /// `PermissionsConfig`; the token only proves the plugin was
    /// granted *some* capability at all).
    pub fn capability_mask(&self) -> u64 {
        let mut mask: u64 = 0;
        for spec in &self.permissions {
            mask |= plugin_api_compat::permission_id_to_bit(&spec.identifier);
        }
        mask
    }

    /// Legacy compatibility: treat a flat `permissions: [..]` list as
    /// a `manifest` with empty `allow`/`deny` for each entry. New
    /// `permissions` (the manifest) is always preferred; this is only
    /// a fallback for configs that still ship the v0.1 shape.
    #[cfg(test)]
    pub fn legacy_strings_to_ids(ids: &[String]) -> Vec<PluginPermissionSpec> {
        ids.iter()
            .map(|id| PluginPermissionSpec {
                identifier: id.clone(),
                allow: Vec::new(),
                deny: Vec::new(),
            })
            .collect()
    }
}

/// Tiny adapter module so [`PluginInstanceConfig::capability_mask`]
/// can re-use the bit-layout in `ferrum-plugin-api` without changing
/// the public surface of that crate.
pub mod plugin_api_compat {
    pub fn permission_id_to_bit(id: &str) -> u64 {
        match id {
            "fs:read" => ferrum_plugin_api::capabilities::Capabilities::FILE_SYSTEM_READ,
            "fs:write" => ferrum_plugin_api::capabilities::Capabilities::FILE_SYSTEM_WRITE,
            "network:fetch" => ferrum_plugin_api::capabilities::Capabilities::NETWORK_HTTP,
            "clipboard" => ferrum_plugin_api::capabilities::Capabilities::SYSTEM_CLIPBOARD,
            _ => {
                eprintln!(
                    "[Capabilities] Warning: Unknown permission '{}' requested. Failing closed for this bit.",
                    id
                );
                0
            }
        }
    }
}

/// P-25: Security policy applied to every WebView in the app.
///
/// `csp` is the `Content-Security-Policy` header value injected into
/// every HTML response served by the embedded asset server and via the
/// Servo `load_web_resource` hook. Defaults to `"default-src 'self'"`,
/// which is the Tauri 2.x recommended baseline.
///
/// `allow_navigation` is a list of URL glob patterns that the
/// WebView is permitted to navigate to. Patterns follow the same shell
/// glob syntax as `ferrum-net` scopes (`*` matches within a path
/// segment, `**` matches across segments). If the list is empty, only
/// the embedded asset server's own origin (`http://127.0.0.1:*`) is
/// allowed; all other navigations are blocked and a
/// `ferrum-navigation-blocked` CustomEvent is fired in JS.
///
/// `allow_ipc` is a list of URL globs whose documents may send IPC
/// messages to Main via the single `http://ferrum.invoke/?payload=…`
/// bridge. Defaults to the asset server's origin only. Documents
/// whose origin does not match any pattern have their invoke
/// intercepted and dropped before reaching Main. The bridge URL is
/// pinned by [`crate::invoke_transport::BRIDGE_HOST`] and the
/// bridge-contract drift test.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SandboxPolicy {
    Strict,
    BestEffort,
    Off,
}

/// Required JavaScript bridge isolation level.
///
/// Servo 0.3 only exposes document-world [`servo::UserScript`] injection, so
/// Ferrumite cannot currently satisfy [`BridgeIsolation::Required`]. Keeping
/// this requirement explicit prevents applications from mistaking a frozen
/// same-world object for an Electron-style isolated context.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BridgeIsolation {
    /// Permit the hardened same-document-world bridge.
    BestEffort,
    /// Refuse startup unless the selected web engine provides a separate JS
    /// realm for the privileged bridge.
    Required,
}

fn default_bridge_isolation() -> BridgeIsolation {
    BridgeIsolation::BestEffort
}

/// Isolation capabilities exposed by the web engine integration compiled into
/// this Ferrumite build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebEngineSecurityCapabilities {
    pub isolated_bridge_world: bool,
}

/// Servo 0.3 executes embedder user scripts in the document's `Window` realm.
pub const WEB_ENGINE_SECURITY_CAPABILITIES: WebEngineSecurityCapabilities =
    WebEngineSecurityCapabilities {
        isolated_bridge_world: false,
    };

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedSecurityRequirement {
    requirement: &'static str,
    engine: &'static str,
}

impl std::fmt::Display for UnsupportedSecurityRequirement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "security requirement '{}' is unavailable with {}; this engine executes the privileged bridge in the document world",
            self.requirement, self.engine
        )
    }
}

impl std::error::Error for UnsupportedSecurityRequirement {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    /// `Content-Security-Policy` header / meta value. Default: `"default-src 'self'"`.  
    /// Set to `""` (empty string) to disable CSP injection entirely.
    #[serde(default = "default_csp")]
    pub csp: String,
    /// Navigation allowlist (URL glob patterns). Empty = asset-server
    /// origin only (recommended default).
    #[serde(default)]
    pub allow_navigation: Vec<String>,
    /// IPC bridge allowlist (URL glob patterns). Empty = asset-server
    /// origin only.
    #[serde(default)]
    pub allow_ipc: Vec<String>,
    /// Sandbox strictness policy for all child processes.
    #[serde(default = "default_sandbox")]
    pub sandbox: SandboxPolicy,
    /// JavaScript bridge isolation requirement. Servo 0.3 supports only
    /// `best_effort`; selecting `required` fails startup instead of silently
    /// weakening the requested boundary.
    #[serde(default = "default_bridge_isolation")]
    pub bridge_isolation: BridgeIsolation,
}

fn default_csp() -> String {
    "default-src 'self'".to_string()
}

fn default_sandbox() -> SandboxPolicy {
    // P-02: strict by default. Apps that need to run unprivileged in a
    // restricted CI / container can explicitly opt into `best_effort` in
    // `ferrum.config.json`. Kernel isolation must be a deliberate choice,
    // not an accident.
    SandboxPolicy::Strict
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            csp: default_csp(),
            allow_navigation: Vec::new(),
            allow_ipc: Vec::new(),
            sandbox: default_sandbox(),
            bridge_isolation: default_bridge_isolation(),
        }
    }
}

impl SecurityConfig {
    pub fn validate_engine_requirements(&self) -> Result<(), UnsupportedSecurityRequirement> {
        if self.bridge_isolation == BridgeIsolation::Required
            && !WEB_ENGINE_SECURITY_CAPABILITIES.isolated_bridge_world
        {
            return Err(UnsupportedSecurityRequirement {
                requirement: "isolated_bridge_world",
                engine: "Servo 0.3",
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FerrumConfig {
    pub app: AppConfig,
    #[serde(default)]
    pub build: BuildConfig,
    #[serde(default)]
    pub window: WindowConfig,
    #[serde(default)]
    pub windows: Vec<WindowConfig>,
    #[serde(default)]
    pub shortcuts: HashMap<String, String>,
    #[serde(default)]
    pub permissions: PermissionsConfig,
    /// P-25: Security policy — navigation allowlist, CSP, IPC origin
    /// allowlist. Defaults to secure-by-default (self-only CSP, no
    /// external navigation, asset-server-origin IPC only).
    #[serde(default)]
    pub security: SecurityConfig,
    /// Single-instance + deep-link configuration. When present, the
    /// framework enforces single-instance (using `bundle_id` as the
    /// lock namespace) and treats any argv token whose scheme is in
    /// `schemes` as a deep-link URL forwarded to the JS shim.
    #[serde(default)]
    pub deep_links: Option<DeepLinksConfig>,
    /// Optional explicit bundle id (e.g. `com.example.myapp`). When
    /// absent, the framework derives one from `app.name` (kebab-cased
    /// + reverse-DNS-style prefix).
    #[serde(default)]
    pub bundle_id: Option<String>,
    /// Auto-updater configuration. When `None`, no on-launch check
    /// is performed; JS-initiated flows still work.
    #[serde(default)]
    pub updater: Option<ferrum_updater::UpdaterConfig>,
    /// P-21: hard-isolated WASM plugin instances. Default empty
    /// (`#[serde(default)]`) so existing config files without a
    /// `plugins` block keep deserialising unchanged. An empty
    /// `instances` list is a no-op at boot — the broker is never
    /// spawned.
    #[serde(default)]
    pub plugins: PluginsConfig,
    #[serde(skip)]
    pub loaded_from_disk: bool,
}

/// Single-instance + URL-scheme config block.
///
/// ```json
/// {
///   "deep_links": {
///     "bundle_id": "com.example.myapp",
///     "schemes": ["myapp", "myapp-staging"],
///     "disabled": false
///   }
/// }
/// ```
///
/// `disabled: true` is useful for tests and CLI tools that want to
/// skip the single-instance check entirely.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepLinksConfig {
    pub bundle_id: Option<String>,
    #[serde(default)]
    pub schemes: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
}

impl DeepLinksConfig {
    pub fn effective_bundle_id(&self, app_name: &str) -> String {
        if let Some(b) = &self.bundle_id {
            return b.clone();
        }
        derive_bundle_id(app_name)
    }
}

pub fn derive_bundle_id(app_name: &str) -> String {
    // Derive from app name: reverse-DNS-ish. Strip non-identifier
    // chars, lowercase, and prepend `com.ferrumite.`.
    let slug: String = app_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "com.ferrumite.app".to_string()
    } else {
        format!("com.ferrumite.{}", trimmed)
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            name: default_app_name(),
            version: default_app_version(),
            helper_restart: HelperRestartConfig::default(),
        }
    }
}

impl Default for FerrumConfig {
    fn default() -> Self {
        let mut shortcuts = HashMap::new();
        shortcuts.insert("F5".to_string(), "Reload".to_string());
        shortcuts.insert("Ctrl+R".to_string(), "Reload".to_string());
        shortcuts.insert("F11".to_string(), "ToggleFullscreen".to_string());
        shortcuts.insert("Escape".to_string(), "ExitFullscreen".to_string());

        Self {
            app: AppConfig::default(),
            build: BuildConfig::default(),
            window: WindowConfig::default(),
            windows: Vec::new(),
            shortcuts,
            permissions: PermissionsConfig::default(),
            security: SecurityConfig::default(),
            deep_links: None,
            bundle_id: None,
            updater: None,
            plugins: PluginsConfig::default(),
            loaded_from_disk: false,
        }
    }
}

impl FerrumConfig {
    pub fn load() -> Self {
        let mut search_path =
            std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let mut config_path = None;
        for _ in 0..5 {
            let candidate = search_path.join("ferrum.config.json");
            if candidate.exists() {
                config_path = Some(candidate);
                break;
            }
            if !search_path.pop() {
                break;
            }
        }

        let config_file_path = match config_path {
            Some(p) => p,
            None => {
                println!(
                    "[Config] ferrum.config.json not found (searched upwards), using default configuration."
                );
                return Self::default();
            }
        };

        match fs::read_to_string(&config_file_path) {
            Ok(content) => match serde_json::from_str::<Self>(&content) {
                Ok(mut config) => {
                    println!("[Config] Loaded successfully from {:?}", config_file_path);
                    // P-19: validate every rule.identifier against the
                    // framework catalogue. Unknown identifiers are
                    // loud-fail-closed — we log a precise error and
                    // fall back to the secure default config (no
                    // rules). A future P-19 follow-up can promote
                    // this to a hard boot-fail once the warning has
                    // had time to propagate.
                    if let Err(unknown) = crate::host::identifiers::validate(&config.permissions) {
                        eprintln!(
                            "[Config] ferrum.config.json at {:?} contains an unknown \
                             capability identifier: {}. Falling back to the secure default \
                             config (no permission rules). See docs/permissions.md for the \
                             canonical identifier catalogue.",
                            config_file_path, unknown
                        );
                        return Self::default();
                    }
                    config.loaded_from_disk = true;
                    config
                }
                Err(err) => {
                    eprintln!(
                        "[Config] Error parsing {:?}: {:?}. Using defaults.",
                        config_file_path, err
                    );
                    Self::default()
                }
            },
            Err(err) => {
                eprintln!(
                    "[Config] Error reading {:?}: {:?}. Using defaults.",
                    config_file_path, err
                );
                Self::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper_watchdog_defaults_are_bounded() {
        let cfg = HelperRestartConfig::default();
        assert!(cfg.watchdog_interval_ms >= 100);
        assert!(cfg.watchdog_timeout_ms >= cfg.watchdog_interval_ms);
    }
    use super::*;

    #[test]
    fn test_default_config() {
        let config = FerrumConfig::default();
        assert_eq!(config.app.name, "Ferrumite App");
        assert_eq!(config.window.title, "Ferrumite App");
        assert_eq!(config.window.width, 800.0);
        assert!(config.window.resizable);
        assert!(config.window.visible);
        assert!(!config.loaded_from_disk);
    }

    /// P-02 / P-21: the framework ships `ferrum.config.template.json`
    /// as the secure-default reference. P-01 removed the demo root
    /// `ferrum.config.json`; this test now asserts the **template**
    /// parses cleanly with the new strict-by-default sandbox and that
    /// `PluginsConfig` is wired up (empty `instances` allowed —
    /// `template.json` does not ship plugins).
    #[test]
    fn template_config_parses_with_strict_defaults() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("ferrum.config.template.json");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| {
            panic!(
                "could not read ferrum.config.template.json at {}: {e}",
                path.display()
            )
        });
        let cfg: FerrumConfig =
            serde_json::from_slice(&bytes).expect("ferrum.config.template.json must parse cleanly");
        assert_eq!(
            cfg.security.sandbox,
            SandboxPolicy::Strict,
            "template must declare strict sandbox"
        );
        assert_eq!(
            cfg.security.bridge_isolation,
            BridgeIsolation::BestEffort,
            "Servo 0.3 templates must state the available bridge isolation level"
        );
        // Template declares a self-only CSP: no remote scripts, no
        // inline handlers, no external fonts. The exact string is the
        // contract — bump this in lockstep with the template file.
        assert!(
            cfg.security.csp.starts_with("default-src 'self'")
                && !cfg.security.csp.contains("http://")
                && !cfg.security.csp.contains("https://"),
            "template CSP must be self-only with no remote origins, got: {:?}",
            cfg.security.csp
        );
        assert!(
            cfg.security.csp.contains("script-src 'self'"),
            "template CSP must pin script-src to self, got: {:?}",
            cfg.security.csp
        );
        assert!(
            cfg.security.allow_navigation.is_empty(),
            "template must ship empty navigation allowlist"
        );
        assert!(
            cfg.security.allow_ipc.is_empty(),
            "template must ship empty IPC allowlist"
        );
    }

    /// P-21: the `plugins` block must deserialise even when it carries
    /// no `instances` (template / minimal example don't ship plugins).
    /// Pre-fix, serde silently dropped the entire `plugins` object
    /// when the field was absent and `instances` was always empty.
    #[test]
    fn plugins_block_parses_when_empty() {
        let json = r#"{
            "app": { "name": "x", "version": "0.1.0" },
            "security": { "sandbox": "strict" },
            "plugins": { "instances": [] }
        }"#;
        let cfg: FerrumConfig = serde_json::from_str(json).expect("must parse");
        assert!(cfg.plugins.instances.is_empty());
        // And the field defaults when missing entirely.
        let cfg2: FerrumConfig =
            serde_json::from_str(r#"{ "app": { "name": "x", "version": "0.1.0" } }"#)
                .expect("must parse");
        assert!(cfg2.plugins.instances.is_empty());
    }

    #[test]
    fn required_bridge_isolation_fails_closed_on_servo_0_3() {
        let security = SecurityConfig {
            bridge_isolation: BridgeIsolation::Required,
            ..SecurityConfig::default()
        };

        let error = security
            .validate_engine_requirements()
            .expect_err("Servo 0.3 must not claim an isolated bridge world");
        assert_eq!(
            error.to_string(),
            "security requirement 'isolated_bridge_world' is unavailable with Servo 0.3; this engine executes the privileged bridge in the document world"
        );
    }

    #[test]
    fn best_effort_bridge_isolation_accepts_the_hardened_same_world_bridge() {
        assert!(
            SecurityConfig::default()
                .validate_engine_requirements()
                .is_ok()
        );
    }

    #[test]
    fn test_json_parsing() {
        let json_data = r#"{
            "app": {
                "name": "Custom App",
                "version": "1.2.3"
            },
            "window": {
                "title": "Custom Window",
                "width": 1280.0,
                "height": 720.0,
                "resizable": false,
                "visible": false,
                "decorations": false,
                "transparent": true,
                "fullscreen": true
            },
            "windows": [
                {
                    "label": "sub-window",
                    "title": "Sub Window",
                    "width": 640.0,
                    "height": 480.0,
                    "resizable": true,
                    "visible": true,
                    "decorations": true,
                    "transparent": false,
                    "fullscreen": false,
                    "html_path": "ui/sub.html"
                }
            ],
            "shortcuts": {
                "F5": "Reload"
            },
            "permissions": {
                "rules": [
                    {
                        "identifier": "fs:read",
                        "allow": ["/tmp/*"],
                        "deny": [{"path": "/tmp/secret.key"}]
                    }
                ]
            }
        }"#;

        let config: FerrumConfig = serde_json::from_str(json_data).unwrap();
        assert_eq!(config.app.name, "Custom App");
        assert_eq!(config.app.version, "1.2.3");
        assert_eq!(config.window.title, "Custom Window");
        assert_eq!(config.window.width, 1280.0);
        assert_eq!(config.window.height, 720.0);
        assert!(!config.window.resizable);
        assert!(!config.window.visible);
        assert!(!config.window.decorations);
        assert!(config.window.transparent);
        assert!(config.window.fullscreen);

        assert_eq!(config.windows.len(), 1);
        assert_eq!(config.windows[0].label, "sub-window");
        assert_eq!(config.windows[0].title, "Sub Window");
        assert_eq!(config.windows[0].width, 640.0);
        assert_eq!(config.windows[0].html_path.as_deref(), Some("ui/sub.html"));

        assert_eq!(config.shortcuts.get("F5").unwrap(), "Reload");
        assert_eq!(config.permissions.rules[0].identifier, "fs:read");

        let first_allow = &config.permissions.rules[0].allow[0];
        match first_allow {
            PermissionScope::Simple(path) => assert_eq!(path, "/tmp/*"),
            _ => panic!("Expected simple string"),
        }

        let first_deny = &config.permissions.rules[0].deny[0];
        match first_deny {
            PermissionScope::Detailed(map) => {
                assert_eq!(
                    map.get("path").unwrap().as_str().unwrap(),
                    "/tmp/secret.key"
                );
            }
            _ => panic!("Expected detailed object"),
        }
    }

    // ─────────────────────────────────────────────────────────────────
    // P-37 — fine-grained plugin manifest tests.
    //
    // These cover the *config* side of P-37:
    //   * The new structured `permissions` schema deserialises
    //     correctly from `ferrum.config.json`.
    //   * `manifest_as_permissions_config` produces a `PermissionsConfig`
    //     that the per-worker enforcer can ingest.
    //   * `capability_mask` derives the right token bitmask from the
    //     manifest identifiers.
    // ─────────────────────────────────────────────────────────────────

    #[test]
    fn structured_plugin_manifest_deserialises() {
        let json = r#"{
            "id": "ferrum-plugin-fs",
            "path": "plugins/ferrum-plugin-fs/target/wasm32-wasip1/release/ferrum_plugin_fs.wasm",
            "permissions": [
                {
                    "identifier": "fs:read",
                    "allow": ["/tmp/ferrumite-plugin/**"],
                    "deny": ["/tmp/ferrumite-plugin/secret.key"]
                },
                {
                    "identifier": "event:emit"
                }
            ]
        }"#;
        let inst: PluginInstanceConfig = serde_json::from_str(json).unwrap();
        assert_eq!(inst.id, "ferrum-plugin-fs");
        assert_eq!(inst.permissions.len(), 2);
        assert_eq!(inst.permissions[0].identifier, "fs:read");
        assert_eq!(inst.permissions[0].allow.len(), 1);
        assert_eq!(inst.permissions[0].deny.len(), 1);
        assert_eq!(inst.permissions[1].identifier, "event:emit");
        assert!(inst.permissions[1].allow.is_empty());
    }

    #[test]
    fn manifest_as_permissions_config_is_scoped() {
        let inst = PluginInstanceConfig {
            id: "demo".into(),
            path: "/tmp/x.wasm".into(),
            permissions: vec![PluginPermissionSpec {
                identifier: "fs:read".into(),
                allow: vec![PermissionScope::Simple("/tmp/ferrumite-plugin/**".into())],
                deny: vec![PermissionScope::Simple(
                    "/tmp/ferrumite-plugin/secret.key".into(),
                )],
            }],
        };
        let cfg = inst.manifest_as_permissions_config();
        assert_eq!(cfg.rules.len(), 1);
        assert_eq!(cfg.rules[0].identifier, "fs:read");
        assert_eq!(cfg.rules[0].allow.len(), 1);
        assert_eq!(cfg.rules[0].deny.len(), 1);
    }

    #[test]
    fn capability_mask_combines_identifiers() {
        let inst = PluginInstanceConfig {
            id: "demo".into(),
            path: "/tmp/x.wasm".into(),
            permissions: vec![
                PluginPermissionSpec {
                    identifier: "fs:read".into(),
                    allow: vec![],
                    deny: vec![],
                },
                PluginPermissionSpec {
                    identifier: "network:fetch".into(),
                    allow: vec![],
                    deny: vec![],
                },
            ],
        };
        let mask = inst.capability_mask();
        let expected = ferrum_plugin_api::capabilities::Capabilities::FILE_SYSTEM_READ
            | ferrum_plugin_api::capabilities::Capabilities::NETWORK_HTTP;
        assert_eq!(mask, expected);
    }

    #[test]
    fn capability_mask_unknown_identifier_contributes_zero() {
        // Unknown identifier -> no bit set, no panic (fail-closed).
        let inst = PluginInstanceConfig {
            id: "demo".into(),
            path: "/tmp/x.wasm".into(),
            permissions: vec![PluginPermissionSpec {
                identifier: "totally-bogus:capability".into(),
                allow: vec![],
                deny: vec![],
            }],
        };
        let mask = inst.capability_mask();
        assert_eq!(mask, 0);
    }
}

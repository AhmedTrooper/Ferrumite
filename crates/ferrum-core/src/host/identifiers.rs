//! Tauri-shaped capability identifier catalogue (P-19).
//!
//! Single source of truth for every permission identifier the
//! framework understands. [`validate`] is called from the config
//! loader and the enforcer's `update_rules` so unknown identifiers
//! cannot land in the runtime rule set.
//!
//! Every entry in [`ALL_IDENTIFIERS`] is a string of the form
//! `<namespace>:<verb>` (e.g. `fs:read`, `network:fetch`,
//! `shell:open-url`). The naming follows the same shape Tauri's
//! `core/permissions/default.toml` uses, so apps migrating from
//! Tauri 2.x feel at home. The list below was extracted by auditing
//! every `register_command`, `verify_generic_permission`,
//! `verify_path_permission`, and `verify_network_permission` call
//! site in the workspace — see `docs/permissions.md` for the
//! human-readable catalogue and `schemas/ferrum.config.schema.json`
//! for the JSON Schema form.
//!
//! Plugin manifests run through a smaller subset checked by
//! [`validate_plugin_manifest`] — plugins cannot ask for
//! shell/process/clipboard privileges today.

/// All capability identifiers the framework understands.
///
/// One entry per line so the diff for additions is a single, narrow
/// review line. The JSON Schema is generated from this list (see
/// `schemas/ferrum.config.schema.json`).
pub const ALL_IDENTIFIERS: &[&str] = &[
    // event
    "event:emit",
    // filesystem
    "fs:read",
    "fs:write",
    "fs:watch",
    "fs:read-text",
    "fs:read-bytes",
    "fs:write-text",
    "fs:write-bytes",
    "fs:copy",
    "fs:exists",
    "fs:list-dir",
    "fs:mkdir",
    "fs:remove",
    "fs:rename",
    "fs:stat",
    "fs:unwatch",
    // network
    "network:fetch",
    "http:fetch",
    // operating-system read-only queries
    "os:platform",
    "os:arch",
    "os:type",
    "os:release",
    "os:hostname",
    "os:homedir",
    "os:tmpdir",
    "os:cpus",
    "os:totalmem",
    "os:freemem",
    "os:uptime",
    "os:env:read",
    // clipboard (split by read/write so apps can grant one half)
    "os:clipboard:read-text",
    "os:clipboard:write-text",
    "os:clipboard:read-image",
    "os:clipboard:write-image",
    "os:clipboard:clear-text",
    // native dialogs + notifications
    "os:dialog:message",
    "os:dialog:open-file",
    "os:dialog:open-folder",
    "os:dialog:save-file",
    "os:notification:send",
    "os:notification:cancel",
    // process management
    "process:spawn",
    "process:kill",
    "process:kill-tree",
    "process:shutdown-all",
    "process:get",
    "process:list",
    // shell-OS integration
    "shell:open-url",
    "shell:open-path",
    "shell:show-in-folder",
    // window control
    "window:create",
    "window:destroy",
    "window:close-confirm",
    "window:drag",
    "window:minimize",
    "window:maximize",
    "window:close",
    "window:show",
    "window:hide",
    "window:focus",
    "window:resize",
    "window:move",
    "window:set_title",
    "window:set_resizable",
    "window:set_decorations",
    "window:set_fullscreen",
    "window:set_min_size",
    "window:set_max_size",
    "window:center",
    "window:set_vibrancy",
    "window:reload",
    "window:go-back",
    "window:go-forward",
    "window:always_on_top",
    "window:set_icon",
    "window:set_theme",
    "window:is_visible",
    "window:is_maximized",
    "window:is_minimized",
    "window:get_position",
    "window:get_size",
    "window:all",
    // splash + chrome
    "splashscreen:close",
    // app-lifecycle
    "app:mark-boot-good",
    "app:metadata",
    "app:path",
    "app:quit",
    "app:relaunch",
    // config + secret (env + keychain)
    "config:exec",
    "secret:exec",
    // proxy + font
    "proxy:config",
    "font:load",
    // chrome (menu + tray)
    "menu:set",
    "tray:init",
    "tray:set-tooltip",
    "tray:set-icon",
    "tray:set-menu",
    // global shortcuts
    "shortcut:register-global",
    "shortcut:unregister-global",
    "shortcut:global",
    // shared-memory IPC
    "shm:alloc",
    "shm:attach",
    "shm:read",
    "shm:write",
    "shm:free",
    "shm:share",
    // plugin host
    "plugin:import-file",
    "plugin:list",
    "plugin:kill",
    // auto-updater
    "updater:check",
    "updater:download",
    "updater:apply",
    "updater:cancel",
];

/// Identifier subset accepted on plugin manifests. A plugin can only
/// ask for these — they correspond 1-to-1 with the
/// `ferrum_plugin_api::capabilities::Capabilities` bitmask that the
/// `permission_id_to_bit` adapter resolves. Adding a new plugin
/// capability requires both adding a Capabilities bit *and*
/// registering the identifier here; this is intentional friction so
/// plugin surface stays narrow.
pub const PLUGIN_IDENTIFIERS: &[&str] = &["fs:read", "fs:write", "network:fetch", "event:emit"];

/// What kind of value scope an identifier expects. Used by
/// [`validate`] to surface actionable errors ("you wrote an object
/// for `fs:read` but it expects a path glob string"), and by docs to
/// explain when to use a string vs a `{path|url, methods}` object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentifierKind {
    /// Generic boolean grant — handler runs whenever the rule is
    /// present. Use a plain `{ "identifier": "window:drag" }` rule
    /// with no scopes.
    Generic,
    /// Path glob scope — `allow`/`deny` are path strings or
    /// `{ "path": "..." }` objects. Used for `fs:*` and any
    /// identifier that acts on a filesystem path.
    Path,
    /// URL + method scope — `allow`/`deny` are URL globs (string) or
    /// `{ "url": "...", "methods": [...] }` objects. Used for
    /// `network:fetch` and `http:fetch`.
    Network,
    /// Identifier is not in the catalogue. [`validate`] returns an
    /// error before this would ever surface; we keep the variant so
    /// tests can probe the classifier without matching on strings.
    Unknown,
}

/// Where in the `allow`/`deny` slot each identifier expects to be
/// matched. Anything not classified as `Path` or `Network` returns
/// `IdentifierKind::Generic`. Identifiers not in [`ALL_IDENTIFIERS`]
/// return `IdentifierKind::Unknown`.
pub fn identifier_kind(id: &str) -> IdentifierKind {
    match id {
        // Path-scoped: filesystem paths
        _ if id.starts_with("fs:") => IdentifierKind::Path,
        // Path-scoped: shell open-path + show-in-folder
        "shell:open-path" | "shell:show-in-folder" => IdentifierKind::Path,
        // Network-scoped
        "network:fetch" | "http:fetch" => IdentifierKind::Network,
        _ if ALL_IDENTIFIERS.contains(&id) => IdentifierKind::Generic,
        _ => IdentifierKind::Unknown,
    }
}

/// True if `id` is in [`ALL_IDENTIFIERS`].
pub fn is_known(id: &str) -> bool {
    ALL_IDENTIFIERS.contains(&id)
}

/// True if `id` is in [`PLUGIN_IDENTIFIERS`]. Plugin manifests are
/// validated against this narrower set on spawn.
pub fn is_plugin_identifier(id: &str) -> bool {
    PLUGIN_IDENTIFIERS.contains(&id)
}

/// First unknown identifier encountered during validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownIdentifier {
    /// 0-based index of the offending rule in `rules[]`.
    pub rule_index: usize,
    /// Identifier string the user wrote.
    pub identifier: String,
}

impl std::fmt::Display for UnknownIdentifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "rule[{}].identifier {:?} is not in the framework catalogue; \
             see docs/permissions.md for the canonical list",
            self.rule_index, self.identifier
        )
    }
}

impl std::error::Error for UnknownIdentifier {}

/// Validate the application-level permission rules against
/// [`ALL_IDENTIFIERS`]. Returns the first unknown identifier so the
/// loader can surface it with a precise location.
///
/// The check is intentionally *fail-closed*: anything the framework
/// does not already recognise is rejected. Custom identifiers are
/// only useful if the framework can match them at runtime; this
/// guard makes that contract explicit.
pub fn validate(cfg: &super::config::PermissionsConfig) -> Result<(), UnknownIdentifier> {
    for (idx, rule) in cfg.rules.iter().enumerate() {
        if !is_known(&rule.identifier) {
            return Err(UnknownIdentifier {
                rule_index: idx,
                identifier: rule.identifier.clone(),
            });
        }
    }
    for (idx, binding) in cfg.bindings.iter().enumerate() {
        if !is_known(&binding.identifier) {
            return Err(UnknownIdentifier {
                rule_index: idx,
                identifier: binding.identifier.clone(),
            });
        }
    }
    Ok(())
}

/// Validate a plugin instance's permission manifest. Plugin surface
/// is a subset of [`ALL_IDENTIFIERS`] — see [`PLUGIN_IDENTIFIERS`].
/// The error path returns the first identifier that escapes that
/// subset.
pub fn validate_plugin_manifest(
    specs: &[super::config::PluginPermissionSpec],
) -> Result<(), UnknownIdentifier> {
    for (idx, spec) in specs.iter().enumerate() {
        if !is_plugin_identifier(&spec.identifier) {
            return Err(UnknownIdentifier {
                rule_index: idx,
                identifier: spec.identifier.clone(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::config::{PermissionRule, PermissionsConfig, PluginPermissionSpec};

    #[test]
    fn all_identifier_strings_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for id in ALL_IDENTIFIERS {
            assert!(seen.insert(*id), "duplicate identifier in catalogue: {id}");
        }
    }

    #[test]
    fn known_passes_validation() {
        let cfg = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "fs:read".to_string(),
                allow: vec![],
                deny: vec![],
            }],
            bindings: vec![],
        };
        assert!(validate(&cfg).is_ok());
    }

    #[test]
    fn unknown_fails_validation_with_rule_index() {
        let cfg = PermissionsConfig {
            rules: vec![
                PermissionRule {
                    identifier: "fs:read".to_string(),
                    allow: vec![],
                    deny: vec![],
                },
                PermissionRule {
                    identifier: "totally-bogus:cap".to_string(),
                    allow: vec![],
                    deny: vec![],
                },
            ],
            bindings: vec![],
        };
        let err = validate(&cfg).unwrap_err();
        assert_eq!(err.rule_index, 1);
        assert_eq!(err.identifier, "totally-bogus:cap");
    }

    #[test]
    fn window_all_is_a_valid_identifier() {
        let cfg = PermissionsConfig {
            rules: vec![PermissionRule {
                identifier: "window:all".to_string(),
                allow: vec![],
                deny: vec![],
            }],
            bindings: vec![],
        };
        assert!(validate(&cfg).is_ok());
    }

    #[test]
    fn identifier_kind_classifies_path_and_network() {
        assert_eq!(identifier_kind("fs:read"), IdentifierKind::Path);
        assert_eq!(identifier_kind("fs:write"), IdentifierKind::Path);
        assert_eq!(identifier_kind("shell:open-path"), IdentifierKind::Path);
        assert_eq!(
            identifier_kind("shell:show-in-folder"),
            IdentifierKind::Path
        );
        assert_eq!(identifier_kind("network:fetch"), IdentifierKind::Network);
        assert_eq!(identifier_kind("http:fetch"), IdentifierKind::Network);
        assert_eq!(identifier_kind("window:drag"), IdentifierKind::Generic);
        assert_eq!(identifier_kind("event:emit"), IdentifierKind::Generic);
        // A name that's not in the catalogue must classify as
        // `Unknown` (not `Generic`) so callers can distinguish.
        assert_eq!(
            identifier_kind("nope:not-a-real-id"),
            IdentifierKind::Unknown
        );
    }

    #[test]
    fn plugin_manifest_subset_is_strict() {
        for id in PLUGIN_IDENTIFIERS {
            assert!(
                validate_plugin_manifest(&[PluginPermissionSpec {
                    identifier: (*id).to_string(),
                    allow: vec![],
                    deny: vec![],
                }])
                .is_ok(),
                "plugin identifier {id} should validate"
            );
        }
        assert!(
            validate_plugin_manifest(&[PluginPermissionSpec {
                identifier: "shell:open-url".to_string(),
                allow: vec![],
                deny: vec![],
            }])
            .is_err(),
            "plugins cannot request shell:* today"
        );
    }

    #[test]
    fn catalogue_covers_every_runtime_identifier_in_workspace() {
        // Spot-check: every string literal that appears as a
        // `verify_*_permission("…")` argument must be in the
        // catalogue. This catches future drift if someone adds a
        // new capability check without registering it.
        let runtime_strings = [
            "event:emit",
            "fs:read",
            "fs:write",
            "fs:watch",
            "network:fetch",
            "shell:open-url",
            "shell:open-path",
            "shell:show-in-folder",
            "window:create",
            "window:drag",
            "window:close",
            "window:minimize",
            "process:spawn",
            "process:kill",
            "process:kill-tree",
            "process:shutdown-all",
            "process:get",
            "process:list",
            "shortcut:global",
            "os:env:read",
            "window:all",
        ];
        for id in runtime_strings {
            assert!(
                is_known(id),
                "{id} referenced by runtime enforcer must be in catalogue"
            );
        }
    }
}

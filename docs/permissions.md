# Permission catalog (P-19)

This document is the **public contract** for capability identifiers in
Ferrumite. Every identifier the framework understands is listed below
together with the namespace it belongs to, the kind of value it
gates, and a one-line description of what it controls.

The same list ships in two machine-readable forms so the contract is
provable:

1. `crates/ferrum-core/src/host/identifiers.rs` →
   `pub const ALL_IDENTIFIERS: &[&str]` is the **Rust source of
   truth**. The boot-time validator (`identifiers::validate`) walks
   this slice for every load.
2. `schemas/ferrum.config.schema.json` is the JSON Schema form that
   editors (and CI gates) use to surface typos before the file is
   loaded. Run any JS validator against your `ferrum.config.json`
   with `ajv validate -s schemas/ferrum.config.schema.json -d
   ferrum.config.json` to catch a misspelled identifier at lint
   time.

## Boot-time validation

`FerrumConfig::load()` walks the `permissions.rules` list and runs
`identifiers::validate` against the catalogue before the resulting
config reaches the enforcer. The contract:

- **Known identifier** — rule is accepted into the live matrix.
- **Unknown identifier** — `validate` returns
  `Err(UnknownIdentifier { rule_index, identifier })`, the loader
  prints a precise `[Config] ... ` message to stderr and **falls back
  to the default config** (no rules). The app boots but every gated
  invoke that relies on the rule will be denied until the typo is
  fixed. A follow-up P-19 task could promote this to a hard boot
  failure — the message is identical either way.

The same validator runs in `CentralizedCapabilityEnforcer::update_rules`,
so any future dynamic reload is also fail-closed.

## Trusted WebView caller bindings

The optional `permissions.bindings` array restricts a capability to trusted
WebView metadata attached by the App helper. A binding never grants a
capability by itself; the matching `permissions.rules` entry is still
required. If any bindings exist for an identifier, an invoke is accepted only
when its window and origin match. `deny_windows` and `deny_origins` always win,
including over a broad `window:all` binding.

```json
"permissions": {
  "rules": [
    { "identifier": "process:spawn" }
  ],
  "bindings": [
    {
      "identifier": "process:spawn",
      "windows": ["main"],
      "origins": ["ferrum://app/**"],
      "deny_windows": ["main-preview-*"],
      "deny_origins": ["https://untrusted.example/**"]
    }
  ]
}
```

Bindings are evaluated in Main using the App helper's validated caller
metadata. JavaScript cannot supply or override this metadata, and plugin
workers cannot assert that they are WebViews.

## Identifier groups

Identifiers follow `<namespace>:<verb>` (for example `fs:read`,
`network:fetch`). The namespace maps cleanly to a Rust-side subsystem;
the verb describes the action.

### `app:*` and `splashscreen:*`

| Identifier | Description |
|---|---|
| `app:mark-boot-good` | Mark the current build as booted successfully so the auto-updater can retire the rollback slot. |
| `app:metadata` | Read the configured application name, version, and bundle identifier. |
| `app:path` | Resolve a framework-owned application data, temporary, or executable path. |
| `app:quit` | Gracefully terminate the Main process and all framework-managed child processes. |
| `app:relaunch` | Gracefully stop the current application and start the same executable with bounded string arguments. |
| `splashscreen:close` | Dismiss the splash window after the main window is ready. |

### `config:*` and `secret:*`

Config and secret exec are the channels apps use to read OS-level
configuration (env, secrets managers) from the helper process. Both
expect `path`-style scopes.

| Identifier | Description |
|---|---|
| `config:exec` | Execute a named config lookup (env / `~/.config/...`). |
| `secret:exec` | Execute a named secret lookup (keychain / secret service). |

### `event:*`

| Identifier | Description |
|---|---|
| `event:emit` | Push a `ferrum-event` to every WebView listening on `window.ferrum.listen`. Generic boolean grant. |

### `fs:*`

Path-scoped identifiers. Allow/deny are path globs (strings) or
detailed `{ "path": "..." }` objects.

| Identifier | Description |
|---|---|
| `fs:read` | Read a file's contents (used by the legacy `fs:read-text` / `fs:read-bytes` paths). Path-scoped. |
| `fs:write` | Write a file's contents (mirrors of `fs:write-text` / `fs:write-bytes`). Path-scoped. |
| `fs:watch` | Subscribe to FSWatcher events for a path (path-scoped). |
| `fs:read-text`  `fs:read-bytes` | Read a file as UTF-8 text or raw bytes. Path-scoped. |
| `fs:write-text` `fs:write-bytes` | Write a file as UTF-8 text or raw bytes. Path-scoped. |
| `fs:copy` | Copy a file (path-scoped on both sides). |
| `fs:exists` | Path exists? boolean path-scoped lookup. |
| `fs:list-dir` | List directory entries. Path-scoped. |
| `fs:mkdir` | Create a directory (recursive). Path-scoped. |
| `fs:remove` | Delete a file or directory. Path-scoped. |
| `fs:rename` | Move a file/directory. Path-scoped on source and destination. |
| `fs:stat` | Read metadata (size, mtime, mode). Path-scoped. |
| `fs:unwatch` | Cancel an active FSWatcher subscription. |

### `network:*`

URL + method-scoped identifiers. Allow/deny are URL globs (strings) or
detailed `{ "url": "...", "methods": [...] }` objects.

| Identifier | Description |
|---|---|
| `network:fetch` | Generic network fetch (used by `http:fetch` and the proxy stack). URL + method-scoped. |
| `http:fetch` | Typed HTTP fetch (returns a structured response). URL + method-scoped. |

### `os:*`

Generic (boolean) identifiers for OS queries except `os:env:read`
which is path-scoped (env-var name with optional glob).

**Read-only queries.** `os:platform`, `os:arch`, `os:type`,
`os:release`, `os:hostname`, `os:homedir`, `os:tmpdir`, `os:cpus`,
`os:totalmem`, `os:freemem`, `os:uptime`. All return a value to the
JS caller; no side effects.

**Environment.** `os:env:read` reads a named environment variable
(path-scoped — the scope is the variable name).

**Clipboard.** Read/write pairs are split so apps can grant one half.

- `os:clipboard:read-text`
- `os:clipboard:write-text`
- `os:clipboard:read-image`
- `os:clipboard:write-image`
- `os:clipboard:clear-text`

**Native dialogs.** `os:dialog:message`, `os:dialog:open-file`,
`os:dialog:open-folder`, `os:dialog:save-file`.

**Notifications.** `os:notification:send`, `os:notification:cancel`.

### `process:*`

Process registry control. Default-deny.

| Identifier | Description |
|---|---|
| `process:spawn` | Spawn a child process from a `spec` payload. |
| `process:kill` | Kill a registered process by id. |
| `process:kill-tree` | Kill a registered process and its descendants. |
| `process:shutdown-all` | Terminate the entire registry tree. |
| `process:get`  `process:list` | Read process metadata. |

### `shell:*`

OS shell integration. `shell:open-url` is URL-scoped (still routes
through `verify_network_permission`); `shell:open-path` and
`shell:show-in-folder` are path-scoped.

| Identifier | Description |
|---|---|
| `shell:open-url` | Open a URL in the system browser. URL-scoped (via `verify_network_permission`). |
| `shell:open-path` | Open a path in the system file manager. Path-scoped. |
| `shell:show-in-folder` | Reveal a file in the system file manager. Path-scoped. |

### `window:*`

Generic (boolean) identifiers for window control. The wildcard
`window:all` is a single rule that grants the entire `window:*`
namespace — convenient for frameless-window apps.

Window operations that mutate the OS frame:

- `window:create`, `window:destroy`, `window:close-confirm`,
  `window:close`
- `window:drag`, `window:minimize`, `window:maximize`
- `window:show`, `window:hide`, `window:focus`
- `window:resize`, `window:move`
- `window:set_title`, `window:set_resizable`,
  `window:set_decorations`, `window:set_fullscreen`
- `window:set_min_size`, `window:set_max_size`
- `window:center`, `window:set_vibrancy`
- `window:reload`, `window:go-back`, `window:go-forward`
- `window:always_on_top`, `window:set_icon`, `window:set_theme`

Read-only queries (return a Promise that resolves with the queried
value):

- `window:is_visible`, `window:is_maximized`, `window:is_minimized`,
  `window:get_position`, `window:get_size`

Wildcard:

- `window:all` — grants the entire window namespace.

### Chrome

| Identifier | Description |
|---|---|
| `menu:set` | Install a system menu on the OS frame. |
| `tray:init`, `tray:set-tooltip`, `tray:set-icon`, `tray:set-menu` | System tray widget lifecycle. |

### Shared-memory IPC

`shm:alloc`, `shm:attach`, `shm:read`, `shm:write`, `shm:free`,
`shm:share` — let two windows share a typed memory segment.

### Other app-internal channels

- `shortcut:register-global`, `shortcut:unregister-global`,
  `shortcut:global` — global keyboard shortcut management.
- `font:load`, `proxy:config` — typographic font loading and outbound
  proxy configuration.
- `plugin:list`, `plugin:kill` — query/terminate a running WASM
  plugin.
- `updater:check`, `updater:download`, `updater:apply`,
  `updater:cancel` — auto-updater control.

## Value scope by `IdentifierKind`

The catalogue classifies every identifier so the loader can give an
actionable error message when the user picks the wrong shape.

| Kind | Scope shape | Example |
|---|---|---|
| `Generic` | `{"identifier": "window:drag"}` | just the rule entry, no scopes. |
| `Path` | string glob or `{ "path": "..." }` object | `{ "identifier": "fs:read", "allow": ["/tmp/**"], "deny": ["/tmp/secret.key"] }` |
| `Network` | URL glob or `{ "url": "...", "methods": ["GET"] }` object | `{ "identifier": "network:fetch", "allow": [{"url": "https://api.example.com", "methods": ["GET", "POST"]}] }` |

The runtime classifier is exposed as
`ferrum_core::host::identifiers::identifier_kind(&str) ->
IdentifierKind`. It's used by the runtime enforcer and by docs
generators; the schema doesn't enforce it (a misconfiguration still
boots, but the relevant path/network check will deny).

## Plugin permission subset

Plugins run in their own `ferrum-helper --type=plugin-worker`
process and call into the framework through a typed `Capabilities`
bitmask (`ferrum_plugin_api::capabilities::Capabilities`). That
bitmask has only **four** entries today:

- `fs:read` → `Capabilities::FILE_SYSTEM_READ`
- `fs:write` → `Capabilities::FILE_SYSTEM_WRITE`
- `network:fetch` → `Capabilities::NETWORK_HTTP`
- `event:emit` → no bit (handled separately)

Plugin manifests are validated against
[`PLUGIN_IDENTIFIERS`](../../crates/ferrum-core/src/host/identifiers.rs)
so a plugin manifest that asks for `shell:open-url` is rejected at
boot. Adding a new plugin capability requires:

1. Defining a new `Capabilities` bit in `ferrum-plugin-api`.
2. Extending `permission_id_to_bit` in `host/config.rs` to map the
   identifier to that bit.
3. Adding the identifier to `PLUGIN_IDENTIFIERS`.

This is intentional friction — the plugin surface stays narrow.

## Worked example

A minimal `ferrum.config.json` that declares two file read scopes,
one wildcard for window controls, and an HTTPS-only network fetch:

```json
{
  "app": { "name": "example", "version": "0.1.0" },
  "security": {
    "csp": "default-src 'self'",
    "allow_navigation": [],
    "allow_ipc": [],
    "sandbox": "strict"
  },
  "permissions": {
    "rules": [
      {
        "identifier": "fs:read",
        "allow": ["$APP_DATA/**", "/tmp/example/**"],
        "deny": ["$APP_DATA/secret.key"]
      },
      {
        "identifier": "network:fetch",
        "allow": [
          { "url": "https://api.example.com", "methods": ["GET", "POST"] }
        ]
      },
      { "identifier": "window:all" }
    ]
  }
}
```

> The `window:all` rule grants the entire `window:*` namespace;
> remove the rule and replace it with the specific verbs your app
> uses (`window:drag`, `window:minimize`, ...) for a tighter
> constraint.

> `$APP_DATA` and `$DOWNLOAD` are expanded at the enforcer — see
> `enforcer::expand_variables`. They resolve to your platform's
> per-user app data and download directories respectively.

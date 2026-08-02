//! Static manifest of the framework's own invoke channels.
//!
//! Ferrumite's built-in bridge surface is implemented by registering
//! closures inside [`crate::app::AppBuilder::build`] — the channel
//! names come from a mix of literal calls and runtime-populated data
//! tables (window command tuples, tray commands, etc.). A static
//! analyser that walks `ferrum-api/src/` would only see the literal
//! half; this table is the authoritative single source of truth so
//! the bridge-contract CI test can verify both directions:
//!
//!   * JS shim invokes a `window:minimize`?  The name MUST appear in
//!     [`BUILTIN_INVOKE_CHANNELS`].
//!   * Rust registers a `window:foo` not in this table?  It's an
//!     unregistered surface — likely dead or undocumented code.
//!
//! Keep this list sorted and grouped by subsystem. Adding a new
//! built-in without listing it here will make `cargo run -p
//! ferrum-bridge-contract -- check` fail in CI — that is the
//! intended behaviour.
pub const BUILTIN_INVOKE_CHANNELS: &[&str] = &[
    // ── Event bus ────────────────────────────────────────────────
    "event:emit",
    "event:listen",
    "event:unlisten",
    // ── Window subsystem ─────────────────────────────────────────
    "window:close",
    "window:close-confirm",
    "window:create",
    "window:destroy",
    "window:focus",
    "window:get_position",
    "window:get_size",
    "window:go-back",
    "window:go-forward",
    "window:hide",
    "window:is_maximized",
    "window:is_minimized",
    "window:is_visible",
    "window:maximize",
    "window:minimize",
    "window:move",
    "window:reload",
    "window:resize",
    "window:set_decorations",
    "window:set_fullscreen",
    "window:set_icon",
    "window:set_max_size",
    "window:set_min_size",
    "window:set_resizable",
    "window:set_theme",
    "window:set_title",
    "window:set_vibrancy",
    "window:show",
    // ── OS integration: clipboard, dialogs, notifications, info, env ──
    "os:arch",
    "os:clipboard:clear-text",
    "os:clipboard:read-image",
    "os:clipboard:read-text",
    "os:clipboard:write-image",
    "os:clipboard:write-text",
    "os:cpus",
    "os:dialog:message",
    "os:dialog:open-file",
    "os:dialog:open-folder",
    "os:dialog:save-file",
    "os:env:read",
    "os:freemem",
    "os:homedir",
    "os:hostname",
    "os:notification:cancel",
    "os:notification:send",
    "os:platform",
    "os:release",
    "os:tmpdir",
    "os:totalmem",
    "os:type",
    "os:uptime",
    // ── Filesystem (P-39) ─────────────────────────────────────────
    "fs:copy",
    "fs:exists",
    "fs:list-dir",
    "fs:mkdir",
    "fs:read-bytes",
    "fs:read-text",
    "fs:remove",
    "fs:rename",
    "fs:stat",
    "fs:watch",
    "fs:write-bytes",
    "fs:write-text",
    "font:load",
    "fs:unwatch",
    // ── Process & shell ──────────────────────────────────────────
    "process:kill-tree",
    "process:shutdown-all",
    "process:spawn",
    "shell:open-path",
    "shell:open-url",
    "shell:show-in-folder",
    // ── Shared-memory bridge ─────────────────────────────────────
    "shm:alloc",
    "shm:attach",
    "shm:free",
    "shm:read",
    "shm:share",
    "shm:write",
    // ── Splashscreen ─────────────────────────────────────────────
    "splashscreen:close",
    // ── System tray ──────────────────────────────────────────────
    "tray:set-icon",
    "tray:set-menu",
    "tray:set-tooltip",
    // ── Updater ──────────────────────────────────────────────────
    "updater:applied",
    "updater:apply",
    "updater:available",
    "updater:cancel",
    "updater:check",
    "updater:download",
    "updater:failed",
    "updater:rolled-back",
    // ── Plugin host (RPC verbs; lifecycle events are listened to
    //                          via the event bus, not invoked here) ──
    "plugin.invoke",
    "plugin:import-file",
    "plugin:kill",
    "plugin:list",
];

# Ferrumite Public Rust API — v0.2 Allowlist

This document is the canonical statement of which Rust items form the
**stable** public API of the `ferrum-api` crate in v0.2.x. Items not on
this list are internal — they may change shape, move crates, or
disappear in a minor release without warning.

If you are an application author, the items below are what you should
reach for. If something is missing, file an issue and we will add it
to the allowlist explicitly.

## Stable v0.2 surface (12 items)

| Item | Path | What it does |
|------|------|--------------|
| `App` | `ferrum_api::App` | Top-level handle to a running Ferrumite app. Use `App::builder()` to construct one and `App::run()` to start the event loop. |
| `AppBuilder` | `ferrum_api::AppBuilder` | Builder for `App`. Configure windows, HTML root, the helper binary path, and shortcut bindings before `build()`. |
| `IntoInvokeResponse` | `ferrum_api::IntoInvokeResponse` | Trait implemented by every command handler return type. The framework provides blanket impls for `serde_json::Value`, `()`, and `Result<T, E>` where `T: Serialize` and `E: Serialize`. |
| `InvokeError` | `ferrum_api::InvokeError` | Canonical `{ code, message }` envelope for handler errors. JS `try { … } catch (e) { if (e.code === 4001) … }` no longer needs string-parsing. |
| `WindowBuilder` | `ferrum_api::WindowBuilder` | Configures a single window before `App::run`. Fluent API — `WindowBuilder::new().title("…").inner_size(1024.0, 768.0).build()`. |
| `WindowRegistry` | `ferrum_api::WindowRegistry` | Tracks windows by label after `App::run` starts. Mostly useful for plugin lookups. |
| `Shortcut`, `ShortcutAction`, `ShortcutManager` | `ferrum_api::shortcut::*` | Keyboard shortcut types. Wired into `ferrum.config.json` `shortcuts` map. |
| `FerrumError`, `Result` | `ferrum_api::error::*` | Crate-wide error type and `Result<T>` alias. Returned from `App::run`, `AppBuilder::build`, and every command handler. |
| `command` | `ferrum_api::command` | Re-export of the `#[command]` procedural macro from `ferrum-macro`. |

## Internal items (use at your own risk)

The following modules are still reachable in source but carry
`#[doc(hidden)]` and are not part of the v0.2 contract:

- `ferrum_api::asset_server` — runtime-only asset server plumbing.
  Don't depend on these symbols — they will move in v0.3.
- `ferrum_api::builtin_channels` — `BUILTIN_INVOKE_CHANNELS` is a
  drift-detection helper used by `ferrum-bridge-contract`. It is
  exposed for tooling only.
- `ferrum_api::ipc` — cross-process IPC types. The `Main` / `helper` /
  `plugin-broker` / `plugin-worker` IPC contract is separate from
  the user-facing `App` API. Plugin authors should import from
  `ferrum_plugin_api::*` instead.

## Why an allowlist?

Electron and Tauri both ship a large `pub` surface area that internal
refactors keep tripping over. Each minor release breaks downstream
apps that imported an "internal" symbol just because it was reachable.
Ferrumite's v0.2 policy is the opposite:

1. The crate root re-exports **only** the 12 stable items above.
2. Other modules are `#[doc(hidden)]` — they show up in source but
   not in `cargo doc` output.
3. A compile-time + run-time test (`public_api_v02::*`) fails the
   build if any item is added to or removed from the allowlist
   without an explicit bump of the count + list.

Adding a new stable item is a deliberate, reviewable commit.
Removing one requires a major version bump.

## Plugin authors

Plugins do **not** import from `ferrum-api`. The plugin contract has
its own crate set and its own allowlist. See
`docs/standard_plugins.md` for the plugin surface.

## Tooling integration

The unit tests in `ferrum_api::public_api_v02::*` (run by `cargo test --workspace`
in CI and `make precommit`) enforce the allowlist at compile time and test time,
including checking that internal modules keep `#[doc(hidden)]`. You can also
verify the generated rustdoc surface locally with `cargo doc --no-deps -p ferrum-api`
(not yet wired as a separate job in `.github/workflows/ci.yml`).

If you find yourself needing an internal symbol from a Ferrumite app
you control, copy the relevant type into your own crate — that keeps
the public surface small for everyone else.

## Versioning

The allowlist snapshot above is for **v0.2**. Adding a new stable item
is a minor bump (e.g. 0.2.0 → 0.2.1). Removing or renaming a stable
item requires a major bump (0.2 → 0.3). Internal module reshuffles are
not versioned at all.

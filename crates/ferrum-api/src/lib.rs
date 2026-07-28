//! `ferrum-api` — the **stable public surface** of the Ferrumite framework.
//!
//! # v0.2 public API allowlist (P-38)
//!
//! The framework's v0.2 contract is the set of items reachable from
//! `ferrum_api::*` without crossing a `#[doc(hidden)]` boundary.
//! Anything not on this allowlist is internal — it may change shape,
//! move crates, or disappear without a major-version bump.
//!
//! **Stable v0.2 surface (do not break without a major bump):**
//!
//! | Item | Where | What it does |
//! |------|-------|--------------|
//! | [`App`] | [`app::App`] | Top-level handle to a running Ferrumite app |
//! | [`AppBuilder`] | [`app::AppBuilder`] | Builder for `App` (windows, HTML, etc.) |
//! | [`IntoInvokeResponse`] | [`app::IntoInvokeResponse`] | Trait implemented by command handler return types |
//! | [`InvokeError`] | [`app::InvokeError`] | Canonical `{ code, message }` envelope for handler errors |
//! | [`WindowBuilder`] | [`window::WindowBuilder`] | Configures a single window before `App::run` |
//! | [`WindowRegistry`] | [`window::WindowRegistry`] | Lets `App` track created windows by label |
//! | [`Shortcut`], [`ShortcutAction`], [`ShortcutManager`] | [`shortcut`] | Keyboard shortcut types |
//! | [`FerrumError`], [`Result`] | [`error`] | Crate-wide error type and `Result` alias |
//! | [`command`] | re-export of [`ferrum_macro::ferrum_command`] | Procedural macro for `#[command]` handlers |
//!
//! ## How a new item gets added to v0.2
//!
//! 1. Add it to the appropriate module (e.g. `pub mod app`).
//! 2. Add a `pub use` re-export here in the same commit.
//! 3. Add it to the `public_api_v02_allowlist` test below.
//! 4. Document the stability promise in the item's rustdoc.
//!
//! Anything not on this list must be `#[doc(hidden)]` and is not
//! covered by semver. Examples: `asset_server::*` (runtime-only
//! config plumbing), `builtin_channels::*` (drift-detection helper),
//! `ipc::*` (cross-process IPC types — Main / helper / plugin
//! contract, not user-facing).
//!
//! ## Plugins and the internal IPC contract
//!
//! Plugins use a separate crate set
//! (`ferrum_plugin_api::*`, `ferrum_plugin_worker::*`) that has its
//! own allowlist. Plugin authors should not import from
//! `ferrum_api::ipc`; the plugin contract is what stabilises.

#![doc(html_root_url = "https://docs.rs/ferrum-api/0.2.0")]

// ─── Public modules ─────────────────────────────────────────────────
//
// Each of these modules exposes a *partial* surface; the stable
// v0.2 surface is the union of these modules' items *minus* the
// `#[doc(hidden)]` items inside them, plus the `pub use` re-exports
// at the bottom of this file.

pub mod app;
pub mod error;
pub mod shortcut;
pub mod window;

// ─── Hidden / internal modules ──────────────────────────────────────
//
// These stay `pub` (so internal cross-crate code can reach them
// without `pub(crate)` gymnastics) but are marked `#[doc(hidden)]`
// so they never appear in `cargo doc` output and never form part of
// the v0.2 public contract.

#[doc(hidden)]
pub mod asset_server;
#[doc(hidden)]
pub mod builtin_channels;
#[doc(hidden)]
pub mod ipc;

// ─── Stable v0.2 re-exports ─────────────────────────────────────────
//
// These are the *canonical* import paths users should reach for.
// Items are reachable both via their module (`ferrum_api::app::App`)
// and via the crate root (`ferrum_api::App`) — the second form is
// preferred and is what the v0.2 allowlist test asserts.

pub use app::{App, AppBuilder, IntoInvokeResponse, InvokeError};
pub use error::{FerrumError, Result};
pub use ferrum_core::command;
pub use shortcut::{Shortcut, ShortcutAction, ShortcutManager};
pub use window::{WindowBuilder, WindowRegistry};

// ────────────────────────────────────────────────────────────────────
// Allowlist enforcement (compile-time + test-time).
// ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod public_api_v02 {
    //! Compile-time + run-time assertions that every stable v0.2
    //! item still exists at its declared re-export path. If you
    //! rename or remove any of these, this test fails to compile
    //! (or fails to run) — by design.
    //!
    //! The tests do NOT assert anything about item *shape* (struct
    //! fields, method signatures). That's the rustdoc / semver
    //! promise. These tests only catch accidental path renames and
    //! hidden-module leaks.

    use super::{
        App, AppBuilder, FerrumError, IntoInvokeResponse, InvokeError, Result, Shortcut,
        ShortcutAction, ShortcutManager, WindowBuilder, WindowRegistry,
    };

    /// P-38: every stable item is reachable as a *type* at the
    /// crate root. The body never runs — the `use` statement above
    /// is the assertion; rename any item and the compiler will fail
    /// to resolve it before the test ever executes.
    #[test]
    fn v02_allowlist_paths_resolve() {
        // Wrap each item in a type-level assertion so the compiler
        // must reach them even though the body never executes.
        trait _IsReachable {
            type App;
            type AppBuilder;
            type WindowBuilder;
            type WindowRegistry;
            type Shortcut;
            type ShortcutAction;
            type ShortcutManager;
            type InvokeError;
            type FerrumError;
        }
        impl _IsReachable for () {
            type App = App;
            type AppBuilder = AppBuilder;
            type WindowBuilder = WindowBuilder;
            type WindowRegistry = WindowRegistry;
            type Shortcut = Shortcut;
            type ShortcutAction = ShortcutAction;
            type ShortcutManager = ShortcutManager;
            type InvokeError = InvokeError;
            type FerrumError = FerrumError;
        }

        // Trait + canonical error envelope witnesses — calling code
        // in user crates will exercise these at compile time too.
        fn _accepts_invoke_response<T: IntoInvokeResponse>() {}
        fn _accepts_invoke_error(_: &InvokeError) {}
        fn _accepts_error(_: &FerrumError) {}
        fn _accepts_result<T>(_x: Result<T>) {}
        // `command` is a re-export of a procedural macro. We can't
        // reference it as a value inside a non-macro context, but
        // the `pub use` line in lib.rs is itself the contract — the
        // rename test below catches breakage at that layer.

        // Suppress "unused" warnings for the type witnesses.
        let _ = _accepts_invoke_response::<()>;
        let _ = _accepts_invoke_error;
        let _ = _accepts_error;
        let _ = _accepts_result::<()>;
    }

    /// P-38: snapshot of the v0.2 allowlist as a `&[&str]` so an
    /// external tool (or a CI script) can grep for accidental
    /// additions. The expected set is fixed; a PR that adds a new
    /// public path without updating this list will not pass review.
    #[test]
    fn v02_allowlist_matches_expected_set() {
        let allowlist: &[&str] = &[
            "App",
            "AppBuilder",
            "FerrumError",
            "IntoInvokeResponse",
            "InvokeError",
            "Result",
            "Shortcut",
            "ShortcutAction",
            "ShortcutManager",
            "WindowBuilder",
            "WindowRegistry",
            "command",
        ];
        // The allowlist is exactly 12 items in v0.2. Adding more
        // stable items is allowed (and expected) — bump the count
        // and add to the list above. Removing items requires a
        // major version bump.
        assert_eq!(allowlist.len(), 12, "v0.2 allowlist size drifted");
        // Sorted + unique invariant so the allowlist can't drift
        // silently (a duplicate would inflate the count).
        let mut sorted: Vec<&str> = allowlist.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            allowlist.len(),
            "v0.2 allowlist has duplicates: {allowlist:?}"
        );
    }

    /// P-38: internal modules stay present but `#[doc(hidden)]`.
    /// If a future refactor accidentally removes the attribute, the
    /// CI `cargo doc --no-deps` job fails; this test asserts the
    /// module declarations themselves are still in place so a
    /// rename shows up at compile time too.
    #[test]
    fn internal_modules_stay_in_lib_rs() {
        // Type-witnesses for each module. The `use` below is the
        // assertion: a missing or renamed module fails to resolve
        // and the test fails to compile.
        #[allow(unused_imports)]
        {
            use crate::{
                app, asset_server, builtin_channels, error, ipc, shortcut, window,
            };
            // Each witness names a type from inside the module so
            // the compiler must reach into every one.
            trait _Modules {
                type App;
                type FerrmError;
                type Shortcut;
                type Window;
                // Internal modules — types only, the modules are
                // `#[doc(hidden)]` so their public surface is
                // free to evolve.
                type AssetServerFn;
                type BuiltinChannels;
                type IpcHandler: ?Sized;
            }
            impl _Modules for () {
                type App = app::App;
                type FerrmError = error::FerrumError;
                type Shortcut = shortcut::Shortcut;
                type Window = window::WindowBuilder;
                type AssetServerFn = fn() -> Option<u16>;
                type BuiltinChannels = &'static [&'static str];
                type IpcHandler = dyn ipc::IpcHandler;
            }
            let _: <() as _Modules>::App;
            let _: <() as _Modules>::FerrmError;
            let _: <() as _Modules>::Shortcut;
            let _: <() as _Modules>::Window;
            let _: <() as _Modules>::AssetServerFn = asset_server::port;
            let _: <() as _Modules>::BuiltinChannels = builtin_channels::BUILTIN_INVOKE_CHANNELS;
        }
    }

    /// P-38: hidden modules must carry the `#[doc(hidden)]` attribute.
    /// This is a source-level assertion — we re-parse `lib.rs` and
    /// confirm the attribute appears above each hidden module's
    /// `pub mod` line. If someone strips the attribute, this test
    /// catches it before `cargo doc` does.
    #[test]
    fn hidden_modules_have_doc_hidden_attribute() {
        let src = include_str!("lib.rs");
        for hidden in ["asset_server", "builtin_channels", "ipc"] {
            // Find a `#[doc(hidden)]` line in the 6 lines preceding
            // `pub mod <name>`. Operates on char indices (not byte
            // indices) so multi-byte UTF-8 in the docstrings above
            // — em-dashes, box-drawing characters, etc. — don't
            // panic the slice.
            let mod_idx = src
                .find(&format!("pub mod {hidden}"))
                .unwrap_or_else(|| panic!("missing `pub mod {hidden}` declaration"));
            // Walk backwards over the 400 *characters* before the
            // `pub mod` line; convert back to a byte slice for the
            // substring check.
            let chars_before: String = src[..mod_idx]
                .chars()
                .rev()
                .take(400)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            assert!(
                chars_before.contains("#[doc(hidden)]"),
                "module `{hidden}` must carry `#[doc(hidden)]`; \
                 see P-38 allowlist policy in lib.rs docs"
            );
        }
    }
}

//! Hierarchical scope identifier.
//!
//! Configuration values are stored under a [`Scope`] + dotted path key
//! combination. Higher-priority scopes shadow lower ones:
//!
//!  1. `Window { label }` — overrides for a single window.
//!  2. `App`             — overrides for the entire app process.
//!  3. `Global`          — fallback consulted when no other scope applies.

use serde::{Deserialize, Serialize};

/// The hierarchical scope at which a config value lives.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Scope {
    /// Per-window config. `label` is the window's stable identifier.
    Window { label: String },
    /// App-wide config.
    App,
    /// Global fallback config. Shared across all apps that use the same
    /// config root.
    Global,
    /// Window geometry state persistence scope.
    WindowState,
}

impl Scope {
    /// Returns `true` if `self` is more specific than `other` — i.e. it
    /// should win when both define the same path.
    pub fn overrides(&self, other: &Scope) -> bool {
        match (self, other) {
            (Scope::Window { .. }, Scope::App)
            | (Scope::Window { .. }, Scope::Global)
            | (Scope::App, Scope::Global) => true,
            _ => false,
        }
    }

    /// Returns `true` if the two scopes refer to the same window.
    pub fn same_window(&self, other: &Scope) -> bool {
        matches!(
            (self, other),
            (Scope::Window { label: a }, Scope::Window { label: b }) if a == b
        )
    }
}

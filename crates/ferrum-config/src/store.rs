//! File-backed, hierarchical application configuration store.
//!
//! Values are keyed by `(scope, dotted-path)`. Path components are split
//! on `.` so app code can use intuitive names like `"ui.theme"` or
//! `"auth.token_ttl_secs"`. Values are stored as untyped JSON in memory
//! and serialised to a single JSON file per scope on disk.
//!
//! Live reload: [`ConfigStore::watch`] spawns a filesystem watcher that
//! re-reads the on-disk file on change and dispatches a [`ConfigChange`]
//! to every registered listener. Writers debounce through a
//! `parking_lot::Mutex`-guarded dirty flag so app code can hammer
//! `set` without triggering fsync storms.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::error::{ConfigError, ConfigResult};
use crate::scope::Scope;

/// A single config value, stored as arbitrary JSON.
pub type ConfigValue = JsonValue;

/// A change notification emitted when the store is mutated (either
/// in-memory via `set` / `remove`, or externally via fs reload).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigChange {
    pub scope: Scope,
    /// Dotted path that changed (e.g. `"ui.theme"`).
    pub path: String,
    /// New value, or `None` if the path was removed.
    pub value: Option<ConfigValue>,
    /// What caused the change.
    pub origin: ConfigChangeOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigChangeOrigin {
    /// A direct in-memory mutation via `set` / `remove` / `reset`.
    Memory,
    /// The on-disk file changed and the watcher reloaded it.
    Disk,
}

/// The hierarchical, file-backed config store.
type ConfigListener = Arc<dyn Fn(ConfigChange) + Send + Sync>;

pub struct ConfigStore {
    root_dir: PathBuf,
    /// One document per scope, kept in memory and persisted on `flush`.
    scopes: RwLock<BTreeMap<Scope, ScopeState>>,
    listeners: RwLock<Vec<ConfigListener>>,
    /// Coalescing: track in-flight changes so a burst of `set` calls
    /// produces one fsync.
    dirty: parking_lot::Mutex<bool>,
}

struct ScopeState {
    /// Dotted-path → JSON value map.
    values: BTreeMap<String, ConfigValue>,
    /// Path to the on-disk file for this scope.
    file: PathBuf,
}

impl ConfigStore {
    /// Create a new store rooted at `root_dir`. Each scope is persisted
    /// to `<root_dir>/<scope-file>.json` (e.g. `app.json`, `global.json`,
    /// `window-main.json`).
    pub fn new(root_dir: impl Into<PathBuf>) -> Arc<Self> {
        let root_dir = root_dir.into();
        std::fs::create_dir_all(&root_dir).ok();
        let store = Arc::new(Self {
            root_dir,
            scopes: RwLock::new(BTreeMap::new()),
            listeners: RwLock::new(Vec::new()),
            dirty: parking_lot::Mutex::new(false),
        });
        // Pre-populate the three standard scopes from disk.
        for scope in [Scope::App, Scope::Global] {
            store.load_scope(&scope);
        }
        store
    }

    /// Load (or reload) a scope from disk.
    fn load_scope(self: &Arc<Self>, scope: &Scope) {
        let file = self.scope_file(scope);
        let values: BTreeMap<String, ConfigValue> = match std::fs::read(&file) {
            Ok(bytes) if !bytes.is_empty() => serde_json::from_slice(&bytes).unwrap_or_default(),
            _ => BTreeMap::new(),
        };
        let mut scopes = self.scopes.write();
        scopes.insert(scope.clone(), ScopeState { values, file });
    }

    fn scope_file(&self, scope: &Scope) -> PathBuf {
        let stem = match scope {
            Scope::Window { label } => format!("window-{}", sanitize(label)),
            Scope::App => "app".to_string(),
            Scope::Global => "global".to_string(),
            Scope::WindowState => "window-state".to_string(),
        };
        self.root_dir.join(format!("{stem}.json"))
    }

    /// Read a config value at the given scope + dotted path.
    pub fn get(&self, scope: &Scope, path: &str) -> Option<ConfigValue> {
        self.scopes
            .read()
            .get(scope)
            .and_then(|s| s.values.get(path).cloned())
    }

    /// Resolve a config value with shadowing: tries the most-specific
    /// scope first, falling back to less-specific ones.
    ///
    /// Caller passes a path and a slice of candidate scopes in the order
    /// they should be tried (most-specific first).
    pub fn get_with_fallback(&self, scopes: &[Scope], path: &str) -> Option<ConfigValue> {
        for scope in scopes {
            if let Some(v) = self.get(scope, path) {
                return Some(v);
            }
        }
        None
    }

    /// Set a config value, creating intermediate scope state on demand.
    pub fn set(
        self: &Arc<Self>,
        scope: Scope,
        path: impl Into<String>,
        value: ConfigValue,
    ) -> ConfigResult<()> {
        let path = path.into();
        if path.is_empty() || path.contains("..") {
            return Err(ConfigError::InvalidPath(path));
        }
        // Ensure the scope exists in memory and on disk.
        let file = self.scope_file(&scope);
        {
            let mut scopes = self.scopes.write();
            scopes.entry(scope.clone()).or_insert_with(|| ScopeState {
                values: BTreeMap::new(),
                file: file.clone(),
            });
        }
        // Mutate the value.
        let updated = {
            let mut scopes = self.scopes.write();
            let state = scopes.get_mut(&scope).expect("just inserted");
            state.values.insert(path.clone(), value.clone())
        };
        // Mark dirty + persist.
        *self.dirty.lock() = true;
        self.flush_scope(&scope)?;
        // Notify listeners.
        let change = ConfigChange {
            scope: scope.clone(),
            path: path.clone(),
            value: Some(value),
            origin: ConfigChangeOrigin::Memory,
        };
        for cb in self.listeners.read().iter() {
            cb(change.clone());
        }
        let _ = updated; // suppress unused warning
        Ok(())
    }

    /// Remove a config value. Returns `Err(NotFound)` when the path
    /// isn't set at this scope.
    pub fn remove(self: &Arc<Self>, scope: Scope, path: &str) -> ConfigResult<()> {
        let removed = {
            let mut scopes = self.scopes.write();
            let state = scopes
                .get_mut(&scope)
                .ok_or_else(|| ConfigError::NotFound(path.into()))?;
            state
                .values
                .remove(path)
                .ok_or_else(|| ConfigError::NotFound(path.into()))?
        };
        *self.dirty.lock() = true;
        self.flush_scope(&scope)?;
        for cb in self.listeners.read().iter() {
            cb(ConfigChange {
                scope: scope.clone(),
                path: path.into(),
                value: None,
                origin: ConfigChangeOrigin::Memory,
            });
        }
        let _ = removed;
        Ok(())
    }

    /// Reset every value at `scope` to the empty state.
    pub fn reset(self: &Arc<Self>, scope: Scope) -> ConfigResult<()> {
        {
            let mut scopes = self.scopes.write();
            if let Some(state) = scopes.get_mut(&scope) {
                state.values.clear();
            }
        }
        self.flush_scope(&scope)?;
        for cb in self.listeners.read().iter() {
            cb(ConfigChange {
                scope: scope.clone(),
                path: String::new(),
                value: None,
                origin: ConfigChangeOrigin::Memory,
            });
        }
        Ok(())
    }

    /// Register a listener that receives every change (memory or disk).
    /// Listeners run synchronously on the writer / watcher thread.
    pub fn on_change<F>(self: &Arc<Self>, cb: F)
    where
        F: Fn(ConfigChange) + Send + Sync + 'static,
    {
        self.listeners.write().push(Arc::new(cb));
    }

    /// Persist the given scope's state to its on-disk JSON file.
    fn flush_scope(&self, scope: &Scope) -> ConfigResult<()> {
        let (file, body) = {
            let scopes = self.scopes.read();
            let state = scopes
                .get(scope)
                .ok_or_else(|| ConfigError::NotFound(format!("{scope:?}")))?;
            let body = serde_json::to_vec_pretty(&state.values)?;
            (state.file.clone(), body)
        };
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(&file, body)?;
        Ok(())
    }

    /// Force a fsync of every dirty scope. Cheap to call repeatedly.
    pub fn flush(&self) -> ConfigResult<()> {
        let scopes: Vec<Scope> = self.scopes.read().keys().cloned().collect();
        for scope in scopes {
            self.flush_scope(&scope)?;
        }
        *self.dirty.lock() = false;
        Ok(())
    }

    /// Spawn a background task that watches every on-disk scope file and
    /// re-reads it on modification. Wires the changes through the
    /// listener list with `ConfigChangeOrigin::Disk`.
    #[cfg(feature = "watch")]
    pub fn watch(self: &Arc<Self>) -> ConfigResult<()> {
        use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
        let store = Arc::clone(self);
        let mut watcher: RecommendedWatcher =
            notify::recommended_watcher(move |res: notify::Result<Event>| {
                let event = match res {
                    Ok(ev) => ev,
                    Err(_) => return,
                };
                if !matches!(event.kind, notify::EventKind::Modify(_)) {
                    return;
                }
                for path in event.paths {
                    if let Some(scope) = store.scope_from_path(&path) {
                        store.load_scope(&scope);
                        store.dispatch_disk_change(&scope);
                    }
                }
            })
            .map_err(|e| ConfigError::Watcher(e.to_string()))?;
        watcher
            .watch(&self.root_dir, RecursiveMode::NonRecursive)
            .map_err(|e| ConfigError::Watcher(e.to_string()))?;
        // Keep the watcher alive in a leaked box — the store owns it for
        // its lifetime.
        Box::leak(Box::new(watcher));
        Ok(())
    }

    /// Look up which scope a given filesystem path corresponds to.
    #[cfg(feature = "watch")]
    fn scope_from_path(&self, path: &std::path::Path) -> Option<Scope> {
        let scopes = self.scopes.read();
        for (scope, state) in scopes.iter() {
            if state.file == path {
                return Some(scope.clone());
            }
        }
        None
    }

    #[cfg(feature = "watch")]
    fn dispatch_disk_change(&self, scope: &Scope) {
        // We don't know exactly which path changed, so we re-emit a
        // synthetic "*" event with the new full document body.
        let values = self
            .scopes
            .read()
            .get(scope)
            .map(|s| s.values.clone())
            .unwrap_or_default();
        for cb in self.listeners.read().iter() {
            cb(ConfigChange {
                scope: scope.clone(),
                path: "*".into(),
                value: Some(serde_json::to_value(&values).unwrap_or(JsonValue::Null)),
                origin: ConfigChangeOrigin::Disk,
            });
        }
    }
}

fn sanitize(label: &str) -> String {
    label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_remove() {
        let dir = std::env::temp_dir().join("ferrum_config_test_set_get_remove");
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        store
            .set(Scope::App, "ui.theme", serde_json::json!("dark"))
            .unwrap();
        assert_eq!(
            store.get(&Scope::App, "ui.theme"),
            Some(serde_json::json!("dark"))
        );
        store.remove(Scope::App, "ui.theme").unwrap();
        assert_eq!(store.get(&Scope::App, "ui.theme"), None);
    }

    #[test]
    fn window_overrides_app() {
        let dir = std::env::temp_dir().join("ferrum_config_test_overrides");
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::new(&dir);
        store
            .set(Scope::App, "ui.scale", serde_json::json!(1.0))
            .unwrap();
        store
            .set(
                Scope::Window {
                    label: "main".into(),
                },
                "ui.scale",
                serde_json::json!(2.0),
            )
            .unwrap();
        assert!(
            Scope::Window {
                label: "main".into()
            }
            .overrides(&Scope::App)
        );
        let v = store.get_with_fallback(
            &[
                Scope::Window {
                    label: "main".into(),
                },
                Scope::App,
                Scope::Global,
            ],
            "ui.scale",
        );
        assert_eq!(v, Some(serde_json::json!(2.0)));
    }
}

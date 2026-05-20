// Inside /crates/ferrum-plugin-api/src/plugin.rs

use crate::context::PluginContext;

/// The foundational contract trait that every Ferrumite plugin must implement.
/// We mark it as non_exhaustive to prevent downstream compilation breaks if lifecycle events expand.
pub trait FerrumPlugin: Send + Sync {
    /// Fired the exact moment the 4th process initializes the plugin module instance within its Wasm runtime loop.
    fn on_load(&self, ctx: PluginContext);

    /// Fired right before the host unloads or purges the plugin linear memory space.
    fn on_unload(&self, ctx: PluginContext);
}

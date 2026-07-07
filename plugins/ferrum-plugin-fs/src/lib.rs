use ferrum_plugin_api::context::PluginContext;
use ferrum_plugin_api::plugin::FerrumPlugin;

pub struct FsPlugin;

impl FsPlugin {
    pub fn new() -> Self {
        Self
    }
}

impl FerrumPlugin for FsPlugin {
    fn on_load(&self, _ctx: PluginContext) {
        println!("[FsPlugin] File system plugin loaded into the sandbox.");
    }

    fn on_unload(&self, _ctx: PluginContext) {
        println!("[FsPlugin] File system plugin unloaded safely.");
    }
}

impl Default for FsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

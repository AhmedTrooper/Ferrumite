// Inside /crates/ferrum-plugin-api/src/context.rs

use crate::capabilities::CapabilityMask;

/// An opaque, handle-backed execution context passed into the plugin instance boundaries.
/// Plugins cannot access raw OS primitives directly; they must interact solely through this facade.
#[derive(Debug, Clone)]
pub struct PluginContext {
    plugin_id: u64,
    token: u64,
    assigned_capabilities: CapabilityMask,
}

impl PluginContext {
    #[inline]
    pub fn new(plugin_id: u64, token: u64, assigned_capabilities: CapabilityMask) -> Self {
        Self {
            plugin_id,
            token,
            assigned_capabilities,
        }
    }

    /// Accesses the unique identification token assigned to this plugin instance by the host router.
    #[inline]
    pub fn plugin_id(&self) -> u64 {
        self.plugin_id
    }

    /// Accesses the unique cryptographic validation token required for cross-process capability verification.
    #[inline]
    pub fn token(&self) -> u64 {
        self.token
    }

    /// Queries whether the plugin's loaded manifest allows a specific system interaction capability.
    #[inline]
    pub fn has_capability(&self, capability_bit: u64) -> bool {
        self.assigned_capabilities.is_enabled(capability_bit)
    }
}

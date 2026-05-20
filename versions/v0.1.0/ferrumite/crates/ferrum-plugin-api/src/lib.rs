// Inside /crates/ferrum-plugin-api/src/lib.rs

pub mod capabilities;
pub mod context;
pub mod event;
pub mod ipc;
pub mod plugin;

// Re-export the primary interfaces for maximum ergonomic clean usage by developers
pub use capabilities::{Capabilities, CapabilityMask};
pub use context::PluginContext;
pub use event::AppEvent;
pub use ipc::{PluginIpcMessage, PluginIpcResponse};
pub use plugin::FerrumPlugin;

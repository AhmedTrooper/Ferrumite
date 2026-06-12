use serde::{Deserialize, Serialize};

pub trait IpcHandler {
    fn handle_message(&self, message: String) -> String;
}

/// Represents a command sent from the Main process or Renderer to a Plugin Broker.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginRequest {
    pub plugin_id: String,
    pub command: String,
    pub payload: Vec<u8>,
}

/// Represents the response returned from a Plugin back to the caller.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginResponse {
    pub request_id: u64,
    pub success: bool,
    pub payload: Vec<u8>,
}

pub struct IpcManager {
    // Basic wrapper to extend later
}

impl IpcManager {
    pub fn new() -> Self {
        Self {}
    }
}

impl Default for IpcManager {
    fn default() -> Self {
        Self::new()
    }
}

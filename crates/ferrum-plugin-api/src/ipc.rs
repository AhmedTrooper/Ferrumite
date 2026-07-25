// Inside /crates/ferrum-plugin-api/src/ipc.rs

// groups a command string with a binary payload so we can send structured requests to plugins
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginIpcMessage {
    pub command: String,
    pub payload: Vec<u8>,
}

// provides a standard success/error format for plugins to reply to main process requests
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginIpcResponse {
    Success(Vec<u8>),
    Error(String),
}

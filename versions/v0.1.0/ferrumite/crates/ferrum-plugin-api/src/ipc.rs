// Inside /crates/ferrum-plugin-api/src/ipc.rs

/// Universal payload box containing raw transactional binary packets passed across process boundaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginIpcMessage {
    pub command: String,
    pub payload: Vec<u8>,
}

/// The standardized, immutable runtime result returned across the zero-copy host ABI pipelines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginIpcResponse {
    Success(Vec<u8>),
    Error(String),
}

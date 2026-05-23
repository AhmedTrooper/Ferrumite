// Inside /crates/ferrum-ipc-protocol/src/messages.rs

use serde::{Deserialize, Serialize};
use ipc_channel::ipc::IpcSender;

/// The initial handshake message sent by a child process to register its communication channel.
#[derive(Debug, Serialize, Deserialize)]
pub struct HandshakeMessage {
    pub sender: IpcSender<Vec<u8>>, // Parent uses this to send to Child
    pub reply_sender: IpcSender<IpcSender<Vec<u8>>>, // Child uses this to receive Parent's sender
}

/// Unique identifier mapping a dedicated plugin instance inside the 4th process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PluginId(pub u64);

/// Cryptographic capabilities validation token distributed by the Main process enforcer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityToken(pub u64);

/// Explicit transaction block mapping cross-process message variations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum MessageType {
    InvokeCommand = 0,
    CommandResponse = 1,
    CapabilityViolation = 2,
    SharedMemorySync = 3,
    WatchdogPing = 4,
    WatchdogPong = 5,
    InitializeRenderer = 6,
    ResizeRenderer = 7,
    MouseEvent = 8,
    KeyboardEvent = 9,
    ScrollEvent = 10,
    HoverEvent = 11,
    LoadPlugin = 12,
    PluginCommand = 13,
    GpuCommand = 14,
    EmitEvent = 15,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CommandRequest {
    pub name: String,
    pub args: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ShmInfo {
    pub os_id: String,
    pub size: usize,
    pub width: u32,
    pub height: u32,
    pub html_content: String,
}

/// The immutable header appended to every binary transport packet inside Ferrumite.
/// We use explicit C representation to maintain exact multi-process network byte ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(C)]
pub struct MessageHeader {
    pub magic: [u8; 4],        // Always b"FRMT"
    pub version: u16,          // Protocol schema version tracker
    pub msg_type: MessageType, // Packet identification category
    pub _reserved: u8,         // Explicit padding byte to keep 32/64-bit bounds aligned perfectly
    pub sequence_id: u32,      // Monotonically increasing request identifier
    pub plugin_id: u64,        // Targeted plugin subsystem identifier
    pub token: u64,            // Capability validation authorization bits
    pub payload_len: u32,      // Exact footprint length of the contiguous binary body
}

impl MessageHeader {
    pub const MAGIC: [u8; 4] = *b"FRMT";
    pub const CURRENT_VERSION: u16 = 1;

    #[inline]
    pub fn new(
        msg_type: MessageType,
        sequence_id: u32,
        plugin_id: u64,
        token: u64,
        payload_len: u32,
    ) -> Self {
        Self {
            magic: Self::MAGIC,
            version: Self::CURRENT_VERSION,
            msg_type,
            _reserved: 0,
            sequence_id,
            plugin_id,
            token,
            payload_len,
        }
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.magic == Self::MAGIC && self.version == Self::CURRENT_VERSION
    }
}

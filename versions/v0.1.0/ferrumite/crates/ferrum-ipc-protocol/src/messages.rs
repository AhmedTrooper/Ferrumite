// Inside /crates/ferrum-ipc-protocol/src/messages.rs

/// Unique identifier mapping a dedicated plugin instance inside the 4th process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PluginId(pub u64);

/// Cryptographic capabilities validation token distributed by the Main process enforcer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityToken(pub u64);

/// Explicit transaction block mapping cross-process message variations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    InvokeCommand = 0,
    CommandResponse = 1,
    CapabilityViolation = 2,
    SharedMemorySync = 3,
    WatchdogPing = 4,
    WatchdogPong = 5,
}

/// The immutable header appended to every binary transport packet inside Ferrumite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, packed)]
pub struct MessageHeader {
    pub magic: [u8; 4],        // Always b"FRMT"
    pub version: u16,          // Protocol schema version tracker
    pub msg_type: MessageType, // Packet identification category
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
            sequence_id,
            plugin_id,
            token,
            payload_len,
        }
    }

    /// Direct validation pass executing in near-zero CPU cycles.
    #[inline]
    pub fn is_valid(&self) -> bool {
        self.magic == Self::MAGIC && self.version == Self::CURRENT_VERSION
    }
}

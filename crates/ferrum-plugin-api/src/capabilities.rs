// Inside /crates/ferrum-plugin-api/src/capabilities.rs

/// Explicit permission bits defining systemic isolation boundaries.
pub struct Capabilities;
impl Capabilities {
    pub const FILE_SYSTEM_READ: u64 = 1 << 0;
    pub const FILE_SYSTEM_WRITE: u64 = 1 << 1;
    pub const NETWORK_HTTP: u64 = 1 << 2;
    pub const SYSTEM_CLIPBOARD: u64 = 1 << 3;
}

/// A compact, high-performance bitmask validation flag structure checked by the Main process enforcer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityMask(pub u64);

impl CapabilityMask {
    #[inline]
    pub fn is_enabled(&self, capability_bit: u64) -> bool {
        (self.0 & capability_bit) != 0
    }

    #[inline]
    pub fn enable(&mut self, capability_bit: u64) {
        self.0 |= capability_bit;
    }
}

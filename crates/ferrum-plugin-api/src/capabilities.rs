// Inside /crates/ferrum-plugin-api/src/capabilities.rs

// defining these as bitflags so we can easily combine them into a single u64 mask
pub struct Capabilities;
impl Capabilities {
    pub const FILE_SYSTEM_READ: u64 = 1 << 0;
    pub const FILE_SYSTEM_WRITE: u64 = 1 << 1;
    pub const NETWORK_HTTP: u64 = 1 << 2;
    pub const SYSTEM_CLIPBOARD: u64 = 1 << 3;
}

// wraps the raw u64 mask to keep bitwise operations out of the rest of the codebase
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

    pub fn permission_ids_to_mask(ids: &[String]) -> u64 {
        let mut mask = 0;
        for id in ids {
            match id.as_str() {
                "fs:read" => mask |= Capabilities::FILE_SYSTEM_READ,
                "fs:write" => mask |= Capabilities::FILE_SYSTEM_WRITE,
                "network:fetch" => mask |= Capabilities::NETWORK_HTTP,
                "clipboard" => mask |= Capabilities::SYSTEM_CLIPBOARD,
                _ => {
                    eprintln!(
                        "[Capabilities] Warning: Unknown permission '{}' requested. Failing closed for this bit.",
                        id
                    );
                }
            }
        }
        mask
    }
}

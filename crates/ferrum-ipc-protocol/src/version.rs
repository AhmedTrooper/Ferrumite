pub const PROTOCOL_VERSION_MAJOR: u16 = 0;
pub const PROTOCOL_VERSION_MINOR: u16 = 2;

pub fn get_protocol_version() -> (u16, u16) {
    (PROTOCOL_VERSION_MAJOR, PROTOCOL_VERSION_MINOR)
}

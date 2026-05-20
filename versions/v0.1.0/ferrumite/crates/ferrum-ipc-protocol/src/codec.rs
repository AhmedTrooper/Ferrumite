// Inside /crates/ferrum-ipc-protocol/src/codec.rs

use crate::messages::MessageHeader;
use std::slice;

/// Critical error conditions triggered during binary payload extraction transformations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    BufferTooSmall,
    InvalidMagic,
    InvalidVersion,
    AlignmentMismatch,
}

/// Transmute a raw byte slice straight into an immutable MessageHeader reference.
/// This executes in zero CPU cycles with absolutely no heap allocations.
#[inline]
pub unsafe fn deserialize_header(bytes: &[u8]) -> Result<&MessageHeader, CodecError> {
    let header_size = std::mem::size_of::<MessageHeader>();

    if bytes.len() < header_size {
        return Err(CodecError::BufferTooSmall);
    }

    let ptr = bytes.as_ptr();
    if (ptr as usize) % std::mem::align_of::<MessageHeader>() != 0 {
        return Err(CodecError::AlignmentMismatch);
    }

    // Edition 2024 Compliance: Raw pointer dereference MUST live inside explicit unsafe block
    let header = unsafe { &*(ptr as *const MessageHeader) };

    if !header.is_valid() {
        if header.magic != MessageHeader::MAGIC {
            return Err(CodecError::InvalidMagic);
        }
        return Err(CodecError::InvalidVersion);
    }

    Ok(header)
}

/// Cast an immutable MessageHeader reference straight down into a raw byte slice
/// to stream over OS-level channels without copying data.
#[inline]
pub fn serialize_header(header: &MessageHeader) -> &[u8] {
    let ptr = header as *const MessageHeader as *const u8;
    let len = std::mem::size_of::<MessageHeader>();

    unsafe { slice::from_raw_parts(ptr, len) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::MessageType;

    #[test]
    fn test_perfect_codec_transmutation_loop() {
        let original_header = MessageHeader::new(
            MessageType::InvokeCommand,
            101,
            42,
            0xABCDEFA0B0C0D0E0,
            2048,
        );

        let serialized_bytes = serialize_header(&original_header);
        assert_eq!(serialized_bytes.len(), std::mem::size_of::<MessageHeader>());

        let deserialized_header = unsafe { deserialize_header(serialized_bytes).unwrap() };

        // Fields read cleanly with zero reference-alignment warnings or errors
        assert_eq!(deserialized_header.sequence_id, 101);
        assert_eq!(deserialized_header.plugin_id, 42);
        assert_eq!(deserialized_header.token, 0xABCDEFA0B0C0D0E0);
        assert_eq!(deserialized_header.payload_len, 2048);
    }
}

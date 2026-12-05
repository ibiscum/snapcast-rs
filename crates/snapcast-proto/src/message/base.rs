//! Base message header — the first 26 bytes of every Snapcast protocol message.

use std::io::{self, Read, Write};

use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};
use thiserror::Error;

use super::MessageType;
use crate::types::Timeval;

/// Errors that can occur during message parsing.
///
/// `#[non_exhaustive]`: new variants may be added in future releases, so
/// downstream `match`es must include a wildcard arm.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProtoError {
    /// An I/O error occurred during read or write.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// A JSON payload failed to (de)serialize.
    ///
    /// Distinct from [`ProtoError::Io`]: a serde failure is a malformed-payload
    /// error, not an I/O failure, and callers may want to treat them differently.
    #[error("JSON payload error: {0}")]
    Json(#[from] serde_json::Error),
    /// A string field declared UTF-8 bytes that were not valid UTF-8.
    #[error("UTF-8 payload error: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
    /// A length-prefixed field declared a size larger than the protocol allows.
    ///
    /// Guards against an untrusted length prefix triggering an unbounded
    /// allocation (DoS / OOM) before the payload bytes are ever read.
    ///
    /// Produced by higher-level payload helpers (`message::wire`,
    /// `message::factory`), not by `BaseMessage::read_from` itself.
    #[error("payload too large: {len} bytes exceeds maximum of {max}")]
    PayloadTooLarge {
        /// The declared length from the wire.
        len: usize,
        /// The maximum accepted length ([`crate::DEFAULT_MAX_PAYLOAD_SIZE`]).
        max: usize,
    },
    /// A typed payload had unread trailing bytes in strict decode mode.
    ///
    /// Produced by typed payload decode (`message::factory`) when strict mode
    /// is enabled.
    #[error("trailing payload bytes: consumed {consumed} of {total}")]
    TrailingPayloadBytes {
        /// Number of bytes consumed by the typed decoder.
        consumed: usize,
        /// Total payload length presented to the decoder.
        total: usize,
    },
}

/// Base message header (26 bytes).
///
/// Every Snapcast protocol message starts with this header, followed by
/// `size` bytes of payload (typed or raw, depending on `msg_type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseMessage {
    /// Type of the message payload.
    pub msg_type: MessageType,
    /// Sequence identifier.
    pub id: u16,
    /// ID of the message this is a response to.
    pub refers_to: u16,
    /// Timestamp when the message was sent.
    pub sent: Timeval,
    /// Timestamp when the message was received.
    pub received: Timeval,
    /// Size of the payload in bytes.
    pub size: u32,
}

impl BaseMessage {
    /// Size of the serialized header in bytes.
    pub const HEADER_SIZE: usize = std::mem::size_of::<u16>() * 3
        + std::mem::size_of::<i32>() * 4
        + std::mem::size_of::<u32>();

    /// Deserialize a base message header from a reader.
    ///
    /// This reads only the fixed-size header and does not validate `size`
    /// against [`crate::DEFAULT_MAX_PAYLOAD_SIZE`]. Payload-size enforcement
    /// happens in higher-level frame/payload helpers.
    pub fn read_from<R: Read>(r: &mut R) -> Result<Self, ProtoError> {
        let raw_type = r.read_u16::<LittleEndian>()?;
        let msg_type = MessageType::from_u16(raw_type);
        let id = r.read_u16::<LittleEndian>()?;
        let refers_to = r.read_u16::<LittleEndian>()?;
        let sent = Timeval::read_from(r)?;
        let received = Timeval::read_from(r)?;
        let size = r.read_u32::<LittleEndian>()?;
        Ok(Self {
            msg_type,
            id,
            refers_to,
            sent,
            received,
            size,
        })
    }

    /// Serialize a base message header to a writer.
    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        w.write_u16::<LittleEndian>(self.msg_type.into())?;
        w.write_u16::<LittleEndian>(self.id)?;
        w.write_u16::<LittleEndian>(self.refers_to)?;
        self.sent.write_to(w)?;
        self.received.write_to(w)?;
        w.write_u32::<LittleEndian>(self.size)?;
        Ok(())
    }

    /// Serialize to a new `Vec<u8>`.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let mut buf = Vec::with_capacity(Self::HEADER_SIZE);
        self.write_to(&mut buf)?;
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Test vector: a Hello message header as the C++ code would serialize it.
    ///
    /// Fields (all little-endian):
    ///   type=5 (Hello), id=1, refersTo=0,
    ///   sent.sec=1000, sent.usec=500000,
    ///   received.sec=0, received.usec=0,
    ///   size=42
    const HELLO_HEADER_BYTES: [u8; 26] = [
        0x05, 0x00, // type = 5 (Hello)
        0x01, 0x00, // id = 1
        0x00, 0x00, // refersTo = 0
        0xE8, 0x03, 0x00, 0x00, // sent.sec = 1000
        0x20, 0xA1, 0x07, 0x00, // sent.usec = 500000
        0x00, 0x00, 0x00, 0x00, // received.sec = 0
        0x00, 0x00, 0x00, 0x00, // received.usec = 0
        0x2A, 0x00, 0x00, 0x00, // size = 42
    ];

    fn hello_header() -> BaseMessage {
        BaseMessage {
            msg_type: MessageType::Hello,
            id: 1,
            refers_to: 0,
            sent: Timeval {
                sec: 1000,
                usec: 500_000,
            },
            received: Timeval { sec: 0, usec: 0 },
            size: 42,
        }
    }

    #[test]
    fn serialize_hello_header() {
        let msg = hello_header();
        let bytes = msg.to_bytes().unwrap();
        assert_eq!(bytes.as_slice(), &HELLO_HEADER_BYTES);
    }

    #[test]
    fn deserialize_hello_header() {
        let mut cursor = io::Cursor::new(&HELLO_HEADER_BYTES);
        let msg = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(msg, hello_header());
    }

    #[test]
    fn round_trip() {
        let original = hello_header();
        let bytes = original.to_bytes().unwrap();
        let mut cursor = io::Cursor::new(&bytes);
        let decoded = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn read_from_consumes_exactly_header_size_bytes() {
        let mut cursor = io::Cursor::new(&HELLO_HEADER_BYTES);
        let _ = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(cursor.position(), BaseMessage::HEADER_SIZE as u64);
    }

    #[test]
    fn header_size_is_26_bytes() {
        let msg = hello_header();
        let bytes = msg.to_bytes().unwrap();
        assert_eq!(bytes.len(), BaseMessage::HEADER_SIZE);
    }

    #[test]
    fn unknown_or_custom_type_maps_by_feature() {
        let mut bad_bytes = HELLO_HEADER_BYTES;
        bad_bytes[0] = 0xFF;
        bad_bytes[1] = 0xFF;
        let mut cursor = io::Cursor::new(&bad_bytes);
        let msg = BaseMessage::read_from(&mut cursor).unwrap();
        #[cfg(not(feature = "custom-protocol"))]
        assert_eq!(msg.msg_type, MessageType::Unknown(0xFFFF));
        #[cfg(feature = "custom-protocol")]
        assert_eq!(msg.msg_type, MessageType::Custom(0xFFFF));
    }

    #[test]
    fn type_boundary_8_and_9_map_as_expected_from_header() {
        let mut bytes_type_8 = HELLO_HEADER_BYTES;
        bytes_type_8[0] = 0x08;
        bytes_type_8[1] = 0x00;
        let mut c8 = io::Cursor::new(&bytes_type_8);
        let msg8 = BaseMessage::read_from(&mut c8).unwrap();
        assert_eq!(msg8.msg_type, MessageType::Error);

        let mut bytes_type_9 = HELLO_HEADER_BYTES;
        bytes_type_9[0] = 0x09;
        bytes_type_9[1] = 0x00;
        let mut c9 = io::Cursor::new(&bytes_type_9);
        let msg9 = BaseMessage::read_from(&mut c9).unwrap();
        #[cfg(not(feature = "custom-protocol"))]
        assert_eq!(msg9.msg_type, MessageType::Unknown(9));
        #[cfg(feature = "custom-protocol")]
        assert_eq!(msg9.msg_type, MessageType::Custom(9));
    }

    #[test]
    fn type_0_and_6_map_as_expected_from_header() {
        let mut bytes_type_0 = HELLO_HEADER_BYTES;
        bytes_type_0[0] = 0x00;
        bytes_type_0[1] = 0x00;
        let mut c0 = io::Cursor::new(&bytes_type_0);
        let msg0 = BaseMessage::read_from(&mut c0).unwrap();
        assert_eq!(msg0.msg_type, MessageType::Base);

        let mut bytes_type_6 = HELLO_HEADER_BYTES;
        bytes_type_6[0] = 0x06;
        bytes_type_6[1] = 0x00;
        let mut c6 = io::Cursor::new(&bytes_type_6);
        let msg6 = BaseMessage::read_from(&mut c6).unwrap();
        assert_eq!(msg6.msg_type, MessageType::StreamTags);
    }

    #[test]
    fn read_from_truncated_header_returns_io_error() {
        for n in 0..BaseMessage::HEADER_SIZE {
            let mut cursor = io::Cursor::new(&HELLO_HEADER_BYTES[..n]);
            let err = BaseMessage::read_from(&mut cursor).unwrap_err();
            assert!(matches!(err, ProtoError::Io(_)), "n={n}, err={err:?}");
        }
    }

    #[test]
    fn read_from_does_not_consume_payload_bytes() {
        let mut with_payload = Vec::from(HELLO_HEADER_BYTES);
        with_payload.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        let mut cursor = io::Cursor::new(&with_payload);
        let _ = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(cursor.position(), BaseMessage::HEADER_SIZE as u64);

        let mut next = [0u8; 1];
        cursor.read_exact(&mut next).unwrap();
        assert_eq!(next[0], 0xAA);
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("intentional test write failure"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_to_propagates_io_error() {
        let mut writer = FailingWriter;
        let err = hello_header().write_to(&mut writer).unwrap_err();
        assert!(matches!(err, ProtoError::Io(_)));
    }

    #[test]
    fn header_size_is_invariant_across_message_types() {
        let variants = [
            MessageType::Hello,
            MessageType::Time,
            MessageType::ServerSettings,
            MessageType::CodecHeader,
            MessageType::WireChunk,
            MessageType::ClientInfo,
            MessageType::Error,
        ];

        for msg_type in variants {
            let msg = BaseMessage {
                msg_type,
                ..hello_header()
            };
            assert_eq!(msg.to_bytes().unwrap().len(), BaseMessage::HEADER_SIZE);
        }
    }

    #[test]
    fn unknown_or_custom_type_round_trips_through_header() {
        let msg = BaseMessage {
            #[cfg(not(feature = "custom-protocol"))]
            msg_type: MessageType::Unknown(0xBEEF),
            #[cfg(feature = "custom-protocol")]
            msg_type: MessageType::Custom(0xBEEF),
            ..hello_header()
        };
        let bytes = msg.to_bytes().unwrap();
        let mut cursor = io::Cursor::new(&bytes);
        let decoded = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(decoded.msg_type, msg.msg_type);
    }

    #[test]
    fn round_trip_preserves_extreme_header_scalars() {
        let original = BaseMessage {
            msg_type: MessageType::Error,
            id: u16::MAX,
            refers_to: 0,
            sent: Timeval {
                sec: i32::MAX,
                usec: i32::MIN,
            },
            received: Timeval {
                sec: i32::MIN,
                usec: i32::MAX,
            },
            size: u32::MAX,
        };
        let bytes = original.to_bytes().unwrap();
        let mut cursor = io::Cursor::new(&bytes);
        let decoded = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn write_to_encodes_scalar_fields_little_endian() {
        let msg = BaseMessage {
            msg_type: MessageType::Unknown(0x1234),
            id: 0xABCD,
            refers_to: 0x00EF,
            sent: Timeval { sec: 1, usec: 2 },
            received: Timeval { sec: 3, usec: 4 },
            size: 0x0102_0304,
        };
        let bytes = msg.to_bytes().unwrap();
        assert_eq!(&bytes[0..2], &[0x34, 0x12]);
        assert_eq!(&bytes[2..4], &[0xCD, 0xAB]);
        assert_eq!(&bytes[4..6], &[0xEF, 0x00]);
        assert_eq!(&bytes[22..26], &[0x04, 0x03, 0x02, 0x01]);
    }

    #[test]
    fn read_from_preserves_declared_payload_size_without_validation() {
        let mut bytes = HELLO_HEADER_BYTES;
        bytes[22..26].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut cursor = io::Cursor::new(&bytes);
        let msg = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(msg.size, u32::MAX);
    }
}

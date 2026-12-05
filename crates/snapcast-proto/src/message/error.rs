//! Error message (type=8).
//!
//! Sent from server to client, e.g. for authentication failures.

use std::io::{Read, Write};

use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};

use crate::message::base::ProtoError;
use crate::message::wire;

/// Error message payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// Numeric error code.
    pub code: u32,
    /// Short error name.
    pub error: String,
    /// Human-readable error description.
    pub message: String,
}

impl Error {
    /// Wire size: u32 code + (u32+error) + (u32+message).
    pub fn wire_size(&self) -> u32 {
        4 + wire::string_wire_size(&self.error) + wire::string_wire_size(&self.message)
    }

    /// Deserialize an error message from a reader.
    pub fn read_from<R: Read>(r: &mut R) -> Result<Self, ProtoError> {
        let code = r.read_u32::<LittleEndian>()?;
        let error = wire::read_string(r)?;
        let message = wire::read_string(r)?;
        Ok(Self {
            code,
            error,
            message,
        })
    }

    /// Serialize an error message to a writer.
    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        w.write_u32::<LittleEndian>(self.code)?;
        wire::write_string(w, &self.error)?;
        wire::write_string(w, &self.message)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::io::{Read, Write};

    use crate::DEFAULT_MAX_PAYLOAD_SIZE;
    use crate::message::base::ProtoError;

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
    fn round_trip() {
        let original = Error {
            code: 401,
            error: "Unauthorized".into(),
            message: "Authentication required".into(),
        };
        let mut buf = Vec::new();
        original.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = Error::read_from(&mut cursor).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn known_bytes_empty() {
        let expected: Vec<u8> = vec![
            0x01, 0x00, 0x00, 0x00, // code = 1
            0x02, 0x00, 0x00, 0x00, // error len = 2
            b'o', b'k', // "ok"
            0x00, 0x00, 0x00, 0x00, // message len = 0
        ];
        let msg = Error {
            code: 1,
            error: "ok".into(),
            message: String::new(),
        };
        let mut buf = Vec::new();
        msg.write_to(&mut buf).unwrap();
        assert_eq!(buf, expected);
    }

    #[test]
    fn wire_size() {
        let msg = Error {
            code: 0,
            error: "err".into(),
            message: "msg".into(),
        };
        // 4 (code) + (4+3) + (4+3) = 18
        assert_eq!(msg.wire_size(), 18);
    }

    #[test]
    fn wire_size_matches_serialized_length() {
        let msgs = [
            Error {
                code: 0,
                error: String::new(),
                message: String::new(),
            },
            Error {
                code: 1234,
                error: "Unauthorized".into(),
                message: "Authentication required".into(),
            },
        ];
        for msg in msgs {
            let mut buf = Vec::new();
            msg.write_to(&mut buf).unwrap();
            assert_eq!(msg.wire_size(), buf.len() as u32);
        }
    }

    #[test]
    fn read_from_truncated_code_errors() {
        let mut cursor = std::io::Cursor::new(vec![0x01, 0x00, 0x00]); // 3/4 bytes
        assert!(matches!(Error::read_from(&mut cursor), Err(ProtoError::Io(_))));
    }

    #[test]
    fn read_from_truncated_error_string_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&4u32.to_le_bytes()); // error len=4
        buf.extend_from_slice(b"er"); // only 2 bytes present
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(Error::read_from(&mut cursor), Err(ProtoError::Io(_))));
    }

    #[test]
    fn read_from_truncated_message_string_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&2u32.to_le_bytes()); // error len=2
        buf.extend_from_slice(b"ok");
        buf.extend_from_slice(&5u32.to_le_bytes()); // message len=5
        buf.extend_from_slice(b"no"); // only 2 bytes present
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(Error::read_from(&mut cursor), Err(ProtoError::Io(_))));
    }

    #[test]
    fn read_from_invalid_utf8_in_error_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&2u32.to_le_bytes()); // error len=2
        buf.extend_from_slice(&[0xFF, 0xFF]); // invalid utf8
        buf.extend_from_slice(&0u32.to_le_bytes()); // empty message
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(Error::read_from(&mut cursor), Err(ProtoError::Utf8(_))));
    }

    #[test]
    fn read_from_invalid_utf8_in_message_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&2u32.to_le_bytes()); // error len=2
        buf.extend_from_slice(b"ok");
        buf.extend_from_slice(&2u32.to_le_bytes()); // message len=2
        buf.extend_from_slice(&[0xFF, 0xFF]); // invalid utf8
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(Error::read_from(&mut cursor), Err(ProtoError::Utf8(_))));
    }

    #[test]
    fn read_from_oversized_error_length_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&(DEFAULT_MAX_PAYLOAD_SIZE + 1).to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn read_from_oversized_message_length_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&2u32.to_le_bytes()); // error len
        buf.extend_from_slice(b"ok");
        buf.extend_from_slice(&(DEFAULT_MAX_PAYLOAD_SIZE + 1).to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn write_to_propagates_io_error() {
        let msg = Error {
            code: 1,
            error: "err".into(),
            message: "msg".into(),
        };
        let mut writer = FailingWriter;
        assert!(matches!(msg.write_to(&mut writer), Err(ProtoError::Io(_))));
    }

    #[test]
    fn write_to_oversized_strings_return_payload_too_large() {
        let oversized_error = Error {
            code: 1,
            error: "x".repeat(DEFAULT_MAX_PAYLOAD_SIZE as usize + 1),
            message: String::new(),
        };
        let mut buf = Vec::new();
        assert!(matches!(
            oversized_error.write_to(&mut buf),
            Err(ProtoError::PayloadTooLarge { .. })
        ));

        let oversized_message = Error {
            code: 1,
            error: "ok".into(),
            message: "x".repeat(DEFAULT_MAX_PAYLOAD_SIZE as usize + 1),
        };
        let mut buf = Vec::new();
        assert!(matches!(
            oversized_message.write_to(&mut buf),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn read_from_does_not_consume_trailing_bytes() {
        let msg = Error {
            code: 7,
            error: "oops".into(),
            message: "details".into(),
        };
        let mut buf = Vec::new();
        msg.write_to(&mut buf).unwrap();
        buf.extend_from_slice(&[0xAA, 0xBB]);

        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = Error::read_from(&mut cursor).unwrap();
        assert_eq!(decoded, msg);
        assert_eq!(cursor.position(), msg.wire_size() as u64);

        let mut trailing = [0u8; 1];
        cursor.read_exact(&mut trailing).unwrap();
        assert_eq!(trailing[0], 0xAA);
    }
}

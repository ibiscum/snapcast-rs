//! Error message (type=8).
//!
//! Sent from server to client, e.g. for authentication failures.

use std::io::{self, Read, Write};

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
    fn write_body<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        w.write_u32::<LittleEndian>(self.code)?;
        wire::write_string(w, &self.error)?;
        wire::write_string(w, &self.message)?;
        Ok(())
    }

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

    /// Deserialize an error message from a byte slice.
    ///
    /// Reads one error payload from the start of `bytes` and ignores trailing
    /// bytes (for example contiguous following frames).
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ProtoError> {
        let mut cursor = io::Cursor::new(bytes);
        Self::read_from(&mut cursor)
    }

    /// Serialize as length-prefixed error payload bytes.
    pub fn to_wire_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let mut buf = Vec::with_capacity(self.wire_size() as usize);
        self.write_body(&mut buf)?;
        Ok(buf)
    }

    /// Serialize an error message to a writer.
    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        self.write_body(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_MAX_PAYLOAD_SIZE;
    use std::io;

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
    fn to_wire_bytes_matches_write_to_output() {
        let msg = Error {
            code: 1234,
            error: "Unauthorized".into(),
            message: "Authentication required".into(),
        };
        let mut via_write = Vec::new();
        msg.write_to(&mut via_write).unwrap();
        let via_bytes = msg.to_wire_bytes().unwrap();
        assert_eq!(via_bytes, via_write);
    }

    #[test]
    fn read_from_truncated_code_errors() {
        let mut cursor = std::io::Cursor::new(vec![0x01, 0x00, 0x00]); // 3/4 bytes
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn read_from_truncated_error_string_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&4u32.to_le_bytes()); // error len=4
        buf.extend_from_slice(b"er"); // only 2 bytes present
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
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
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn read_from_invalid_utf8_in_error_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes()); // code
        buf.extend_from_slice(&2u32.to_le_bytes()); // error len=2
        buf.extend_from_slice(&[0xFF, 0xFF]); // invalid utf8
        buf.extend_from_slice(&0u32.to_le_bytes()); // empty message
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::Utf8(_))
        ));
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
        assert!(matches!(
            Error::read_from(&mut cursor),
            Err(ProtoError::Utf8(_))
        ));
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
    fn from_slice_accepts_trailing_bytes() {
        let msg = Error {
            code: 1,
            error: "ok".into(),
            message: "done".into(),
        };
        let mut buf = msg.to_wire_bytes().unwrap();
        buf.extend_from_slice(&[0xAA, 0xBB]);
        let decoded = Error::from_slice(&buf).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn from_slice_short_input_is_io_error() {
        for n in 0..4 {
            let err = Error::from_slice(&[0u8; 4][..n]).unwrap_err();
            assert!(matches!(err, ProtoError::Io(_)), "n={n}, err={err:?}");
        }
    }

    #[test]
    fn read_from_consumes_only_declared_payload_and_leaves_trailing_bytes() {
        let msg = Error {
            code: 1,
            error: "ok".into(),
            message: "done".into(),
        };
        let mut buf = msg.to_wire_bytes().unwrap();
        buf.extend_from_slice(&[0xAA, 0xBB]);
        let mut cursor = std::io::Cursor::new(buf);
        let decoded = Error::read_from(&mut cursor).unwrap();
        assert_eq!(decoded, msg);
        let mut trailing = [0u8; 2];
        use std::io::Read as _;
        cursor.read_exact(&mut trailing).unwrap();
        assert_eq!(trailing, [0xAA, 0xBB]);
    }

    #[test]
    fn write_to_propagates_io_error() {
        let msg = Error {
            code: 1,
            error: "ok".into(),
            message: "done".into(),
        };
        let mut writer = FailingWriter;
        assert!(matches!(msg.write_to(&mut writer), Err(ProtoError::Io(_))));
    }
}

//! Wire format helpers for length-prefixed strings, byte arrays, and JSON payloads.

use std::io::{Read, Write};

use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::DEFAULT_MAX_PAYLOAD_SIZE;
use crate::message::base::ProtoError;

/// Read a u32 LE length prefix and validate it against [`DEFAULT_MAX_PAYLOAD_SIZE`].
///
/// A malicious or corrupt frame can claim a multi-gigabyte length; allocating
/// `vec![0u8; len]` from that untrusted value before reading the bytes is an
/// unbounded-allocation DoS. Reject oversized fields up front instead.
fn read_checked_len<R: Read>(r: &mut R) -> Result<usize, ProtoError> {
    let len = r.read_u32::<LittleEndian>()?;
    if len > DEFAULT_MAX_PAYLOAD_SIZE {
        return Err(ProtoError::PayloadTooLarge {
            len: len as usize,
            max: DEFAULT_MAX_PAYLOAD_SIZE as usize,
        });
    }
    Ok(len as usize)
}

/// Validate that an outbound length stays within protocol bounds.
fn ensure_checked_len(len: usize) -> Result<(), ProtoError> {
    if len > DEFAULT_MAX_PAYLOAD_SIZE as usize {
        return Err(ProtoError::PayloadTooLarge {
            len,
            max: DEFAULT_MAX_PAYLOAD_SIZE as usize,
        });
    }
    Ok(())
}

/// Read a length-prefixed string (u32 LE length + UTF-8 bytes).
pub fn read_string<R: Read>(r: &mut R) -> Result<String, ProtoError> {
    let len = read_checked_len(r)?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8(buf)?)
}

/// Write a length-prefixed string (u32 LE length + UTF-8 bytes).
pub fn write_string<W: Write>(w: &mut W, s: &str) -> Result<(), ProtoError> {
    ensure_checked_len(s.len())?;
    w.write_u32::<LittleEndian>(s.len() as u32)?;
    w.write_all(s.as_bytes())?;
    Ok(())
}

/// Read a length-prefixed byte array (u32 LE length + bytes).
pub fn read_bytes<R: Read>(r: &mut R) -> Result<Vec<u8>, ProtoError> {
    let len = read_checked_len(r)?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Write a length-prefixed byte array (u32 LE length + bytes).
pub fn write_bytes<W: Write>(w: &mut W, data: &[u8]) -> Result<(), ProtoError> {
    ensure_checked_len(data.len())?;
    w.write_u32::<LittleEndian>(data.len() as u32)?;
    w.write_all(data)?;
    Ok(())
}

/// Size of a length-prefixed string on the wire.
pub fn string_wire_size(s: &str) -> u32 {
    4 + s.len() as u32
}

/// Read a length-prefixed JSON payload (u32 LE length + UTF-8 JSON).
///
/// Shared by the JSON-bodied messages (Hello, ServerSettings, ClientInfo) so
/// the read/parse path lives in one place. A serde failure surfaces as
/// [`ProtoError::Json`], not mislabeled as an I/O error.
pub fn read_json<R: Read, T: DeserializeOwned>(r: &mut R) -> Result<T, ProtoError> {
    let json = read_string(r)?;
    Ok(serde_json::from_str(&json)?)
}

/// Write a value as a length-prefixed JSON payload (u32 LE length + UTF-8 JSON).
pub fn write_json<W: Write, T: Serialize>(w: &mut W, value: &T) -> Result<(), ProtoError> {
    let json = serde_json::to_vec(value)?;
    write_bytes(w, &json)
}

/// Wire size of a value serialized as a length-prefixed JSON payload.
///
/// This helper is used by protocol payload structs whose JSON serialization is
/// expected to succeed. If a type's `Serialize` implementation fails at
/// runtime, this function panics rather than returning an incorrect size.
pub fn json_wire_size<T: Serialize>(value: &T) -> u32 {
    let json = serde_json::to_string(value).expect("JSON payload serialization is infallible");
    string_wire_size(&json)
}

/// Size of a length-prefixed byte array on the wire.
pub fn bytes_wire_size(data: &[u8]) -> u32 {
    4 + data.len() as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("forced write failure"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct JsonFixture {
        value: u32,
        flag: bool,
    }

    #[test]
    fn round_trip_string() {
        let mut buf = Vec::new();
        write_string(&mut buf, "flac").unwrap();
        // 4 bytes length + 4 bytes "flac"
        assert_eq!(buf, [0x04, 0x00, 0x00, 0x00, b'f', b'l', b'a', b'c']);
        let mut cursor = std::io::Cursor::new(&buf);
        let s = read_string(&mut cursor).unwrap();
        assert_eq!(s, "flac");
    }

    #[test]
    fn round_trip_bytes() {
        let data = vec![0xDE, 0xAD, 0xBE, 0xEF];
        let mut buf = Vec::new();
        write_bytes(&mut buf, &data).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = read_bytes(&mut cursor).unwrap();
        assert_eq!(decoded, data);
    }

    #[test]
    fn empty_bytes_round_trip() {
        let mut buf = Vec::new();
        write_bytes(&mut buf, &[]).unwrap();
        assert_eq!(buf, [0x00, 0x00, 0x00, 0x00]);
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = read_bytes(&mut cursor).unwrap();
        assert_eq!(decoded.len(), 0);
    }

    #[test]
    fn empty_string() {
        let mut buf = Vec::new();
        write_string(&mut buf, "").unwrap();
        assert_eq!(buf, [0x00, 0x00, 0x00, 0x00]);
        let mut cursor = std::io::Cursor::new(&buf);
        let s = read_string(&mut cursor).unwrap();
        assert_eq!(s, "");
    }

    #[test]
    fn oversized_length_is_rejected_without_allocating() {
        // A 4-byte prefix claiming ~4 GiB, with no payload bytes following.
        // The guard must reject it instead of attempting `vec![0u8; 0xFFFFFFFF]`.
        let prefix = [0xFF, 0xFF, 0xFF, 0xFF];

        let mut cursor = std::io::Cursor::new(&prefix);
        match read_string(&mut cursor) {
            Err(ProtoError::PayloadTooLarge { len, max }) => {
                assert_eq!(len, 0xFFFF_FFFF);
                assert_eq!(max, DEFAULT_MAX_PAYLOAD_SIZE as usize);
            }
            other => panic!("expected PayloadTooLarge, got {other:?}"),
        }

        let mut cursor = std::io::Cursor::new(&prefix);
        assert!(matches!(
            read_bytes(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn max_allowed_length_passes_guard() {
        // Exactly the cap is accepted by the length check (then fails on the
        // truncated body via read_exact — i.e. NOT PayloadTooLarge).
        let mut prefix = Vec::new();
        prefix.extend_from_slice(&DEFAULT_MAX_PAYLOAD_SIZE.to_le_bytes());
        let mut cursor = std::io::Cursor::new(&prefix);
        assert!(matches!(read_bytes(&mut cursor), Err(ProtoError::Io(_))));
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let buf = vec![
            0x02, 0x00, 0x00, 0x00, // len = 2
            0xFF, 0xFF, // invalid UTF-8 sequence
        ];
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(read_string(&mut cursor), Err(ProtoError::Utf8(_))));
    }

    #[test]
    fn truncated_length_prefix_is_io_error() {
        for len in [0usize, 1, 2, 3] {
            let data = vec![0u8; len];
            let mut cursor = std::io::Cursor::new(&data);
            assert!(matches!(read_string(&mut cursor), Err(ProtoError::Io(_))));

            let mut cursor = std::io::Cursor::new(&data);
            assert!(matches!(read_bytes(&mut cursor), Err(ProtoError::Io(_))));
        }
    }

    #[test]
    fn round_trip_json() {
        let original = JsonFixture {
            value: 42,
            flag: true,
        };
        let mut buf = Vec::new();
        write_json(&mut buf, &original).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded: JsonFixture = read_json(&mut cursor).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn write_json_matches_write_string_wire_format() {
        let payload = JsonFixture {
            value: 42,
            flag: true,
        };
        let expected_json = serde_json::to_string(&payload).unwrap();

        let mut via_write_string = Vec::new();
        write_string(&mut via_write_string, &expected_json).unwrap();

        let mut via_write_json = Vec::new();
        write_json(&mut via_write_json, &payload).unwrap();

        assert_eq!(via_write_json, via_write_string);
    }

    #[test]
    fn malformed_json_is_json_error() {
        let bad = b"{\"value\":,}";
        let mut buf = Vec::new();
        buf.extend_from_slice(&(bad.len() as u32).to_le_bytes());
        buf.extend_from_slice(bad);
        let mut cursor = std::io::Cursor::new(&buf);
        assert!(matches!(
            read_json::<_, JsonFixture>(&mut cursor),
            Err(ProtoError::Json(_))
        ));
    }

    #[test]
    fn read_json_consumes_only_declared_payload_and_leaves_trailing_bytes() {
        let payload = br#"{"value":7,"flag":false}"#;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
        buf.extend_from_slice(&[0xAA, 0xBB]);
        let mut cursor = std::io::Cursor::new(buf);
        let decoded: JsonFixture = read_json(&mut cursor).unwrap();
        assert_eq!(
            decoded,
            JsonFixture {
                value: 7,
                flag: false,
            }
        );
        let mut trailing = [0u8; 2];
        use std::io::Read as _;
        cursor.read_exact(&mut trailing).unwrap();
        assert_eq!(trailing, [0xAA, 0xBB]);
    }

    #[test]
    fn json_wire_size_matches_serialized_length() {
        let payload = JsonFixture {
            value: 7,
            flag: false,
        };
        let mut buf = Vec::new();
        write_json(&mut buf, &payload).unwrap();
        assert_eq!(json_wire_size(&payload), buf.len() as u32);
    }

    #[test]
    fn oversized_outbound_is_rejected() {
        let oversized = vec![0u8; DEFAULT_MAX_PAYLOAD_SIZE as usize + 1];
        let mut buf = Vec::new();
        assert!(matches!(
            write_bytes(&mut buf, &oversized),
            Err(ProtoError::PayloadTooLarge { .. })
        ));

        let oversized_text = "x".repeat(DEFAULT_MAX_PAYLOAD_SIZE as usize + 1);
        assert!(matches!(
            write_string(&mut buf, &oversized_text),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn max_outbound_length_is_accepted() {
        let mut buf = Vec::new();
        let max_bytes = vec![0u8; DEFAULT_MAX_PAYLOAD_SIZE as usize];
        write_bytes(&mut buf, &max_bytes).unwrap();
        assert_eq!(buf.len(), max_bytes.len() + 4);

        let max_text = "x".repeat(DEFAULT_MAX_PAYLOAD_SIZE as usize);
        let mut str_buf = Vec::new();
        write_string(&mut str_buf, &max_text).unwrap();
        assert_eq!(str_buf.len(), max_text.len() + 4);
    }

    #[test]
    fn write_helpers_propagate_io_errors() {
        let mut writer = FailingWriter;
        assert!(matches!(
            write_string(&mut writer, "abc"),
            Err(ProtoError::Io(_))
        ));

        let mut writer = FailingWriter;
        assert!(matches!(
            write_bytes(&mut writer, &[1, 2, 3]),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn write_json_propagates_io_errors() {
        let payload = JsonFixture {
            value: 1,
            flag: true,
        };
        let mut writer = FailingWriter;
        assert!(matches!(
            write_json(&mut writer, &payload),
            Err(ProtoError::Io(_))
        ));
    }
}

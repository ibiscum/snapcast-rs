//! Client Info message (type=7).
//!
//! Sent from client to server to report volume and mute state changes.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::message::base::ProtoError;
use crate::message::wire;

/// Client info JSON payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    /// Playback volume (typically 0–100).
    ///
    /// This proto layer preserves wire values as-is and does not enforce
    /// policy bounds; range clamping/validation belongs to higher layers.
    pub volume: u16,
    /// Whether the client is muted.
    pub muted: bool,
}

impl ClientInfo {
    /// Wire size of the JSON payload including length prefix.
    pub fn wire_size(&self) -> u32 {
        wire::json_wire_size(self)
    }

    /// Deserialize client info from a reader.
    pub fn read_from<R: Read>(r: &mut R) -> Result<Self, ProtoError> {
        wire::read_json(r)
    }

    /// Deserialize client info from a byte slice.
    ///
    /// Reads one length-prefixed JSON payload from the start of `bytes` and
    /// ignores trailing bytes (for example contiguous following frames).
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ProtoError> {
        let mut cursor = io::Cursor::new(bytes);
        Self::read_from(&mut cursor)
    }

    /// Serialize as length-prefixed JSON payload bytes.
    pub fn to_wire_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let mut buf = Vec::new();
        wire::write_json(&mut buf, self)?;
        Ok(buf)
    }

    /// Serialize client info to a writer.
    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        let bytes = self.to_wire_bytes()?;
        w.write_all(&bytes)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_MAX_PAYLOAD_SIZE;
    use crate::message::base::ProtoError;

    #[test]
    fn round_trip() {
        let original = ClientInfo {
            volume: 75,
            muted: false,
        };
        let mut buf = Vec::new();
        original.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = ClientInfo::read_from(&mut cursor).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn deserialize_json_payload_fields() {
        let json = r#"{"volume":100,"muted":false}"#;
        let ci: ClientInfo = serde_json::from_str(json).unwrap();
        assert_eq!(ci.volume, 100);
        assert!(!ci.muted);
    }

    #[test]
    fn wire_size_matches_serialized_length() {
        let ci = ClientInfo {
            volume: 42,
            muted: true,
        };
        let mut buf = Vec::new();
        ci.write_to(&mut buf).unwrap();
        assert_eq!(ci.wire_size(), buf.len() as u32);
    }

    #[test]
    fn to_wire_bytes_matches_write_to_output() {
        let ci = ClientInfo {
            volume: 42,
            muted: true,
        };
        let mut via_write = Vec::new();
        ci.write_to(&mut via_write).unwrap();
        let via_bytes = ci.to_wire_bytes().unwrap();
        assert_eq!(via_bytes, via_write);
    }

    #[test]
    fn read_from_truncated_json_payload_errors() {
        // Declared length is 10 bytes, payload provides only 5 bytes.
        let mut buf = Vec::new();
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(b"{\"vol");
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            ClientInfo::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn read_from_invalid_json_errors() {
        let bad = b"{\"volume\":,}";
        let mut buf = Vec::new();
        buf.extend_from_slice(&(bad.len() as u32).to_le_bytes());
        buf.extend_from_slice(bad);
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            ClientInfo::read_from(&mut cursor),
            Err(ProtoError::Json(_))
        ));
    }

    #[test]
    fn read_from_oversized_json_payload_is_payload_too_large() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(DEFAULT_MAX_PAYLOAD_SIZE + 1).to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            ClientInfo::read_from(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn read_from_invalid_utf8_json_payload_is_utf8_error() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&[0xFF, 0xFF]);
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            ClientInfo::read_from(&mut cursor),
            Err(ProtoError::Utf8(_))
        ));
    }

    #[test]
    fn out_of_range_volume_is_preserved_at_proto_layer() {
        let ci = ClientInfo {
            volume: u16::MAX,
            muted: true,
        };
        let mut buf = Vec::new();
        ci.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = ClientInfo::read_from(&mut cursor).unwrap();
        assert_eq!(decoded.volume, u16::MAX);
        assert!(decoded.muted);
    }

    #[test]
    fn serde_missing_muted_required_field_fails() {
        let json = r#"{"volume":50}"#;
        assert!(serde_json::from_str::<ClientInfo>(json).is_err());
    }

    #[test]
    fn serde_missing_volume_required_field_fails() {
        let json = r#"{"muted":false}"#;
        assert!(serde_json::from_str::<ClientInfo>(json).is_err());
    }

    #[test]
    fn serde_wrong_field_types_fail() {
        for json in [
            r#"{"volume":"50","muted":false}"#,
            r#"{"volume":50,"muted":"false"}"#,
        ] {
            assert!(serde_json::from_str::<ClientInfo>(json).is_err(), "{json}");
        }
    }

    #[test]
    fn serde_unknown_field_is_ignored() {
        let json = r#"{"volume":50,"muted":false,"extra":"ignored"}"#;
        let ci: ClientInfo = serde_json::from_str(json).unwrap();
        assert_eq!(ci.volume, 50);
        assert!(!ci.muted);
    }

    #[test]
    fn read_from_consumes_only_declared_payload_and_leaves_trailing_bytes() {
        let payload = br#"{"volume":33,"muted":true}"#;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
        buf.extend_from_slice(&[0xAA, 0xBB]);
        let mut cursor = std::io::Cursor::new(buf);
        let ci = ClientInfo::read_from(&mut cursor).unwrap();
        assert_eq!(ci.volume, 33);
        assert!(ci.muted);
        let mut trailing = [0u8; 2];
        use std::io::Read as _;
        cursor.read_exact(&mut trailing).unwrap();
        assert_eq!(trailing, [0xAA, 0xBB]);
    }

    #[test]
    fn from_slice_accepts_trailing_bytes() {
        let payload = br#"{"volume":33,"muted":true}"#;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
        buf.extend_from_slice(&[0xAA, 0xBB]);
        let ci = ClientInfo::from_slice(&buf).unwrap();
        assert_eq!(ci.volume, 33);
        assert!(ci.muted);
    }

    #[test]
    fn from_slice_short_input_is_io_error() {
        for n in 0..4 {
            let err = ClientInfo::from_slice(&[0u8; 4][..n]).unwrap_err();
            assert!(matches!(err, ProtoError::Io(_)), "n={n}, err={err:?}");
        }
    }
}

//! Hello message (type=5).
//!
//! Sent by the client when connecting to the server. Contains client
//! identification and optional authentication info as a JSON payload.

use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::message::base::ProtoError;
use crate::message::wire;

/// Authentication info (optional).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auth {
    /// Authentication scheme (e.g. "Basic").
    pub scheme: String,
    /// Scheme-specific parameter (e.g. base64 credentials).
    pub param: String,
}

/// Hello message JSON payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Hello {
    /// Client MAC address.
    #[serde(rename = "MAC")]
    pub mac: String,
    /// Client hostname.
    pub host_name: String,
    /// Client software version.
    pub version: String,
    /// Client application name.
    pub client_name: String,
    /// Client operating system.
    #[serde(rename = "OS")]
    pub os: String,
    /// Client CPU architecture.
    pub arch: String,
    /// Client instance number.
    pub instance: u32,
    /// Unique client identifier.
    #[serde(rename = "ID")]
    pub id: String,
    /// Protocol version supported by the client.
    pub snap_stream_protocol_version: u32,
    /// Optional authentication info.
    ///
    /// Omitted on serialization when `None`; accepted as absent on deserialize.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth: Option<Auth>,
}

impl Hello {
    /// Wire size: u32 length prefix + JSON bytes.
    pub fn wire_size(&self) -> u32 {
        wire::json_wire_size(self)
    }

    /// Deserialize a Hello message from a reader.
    pub fn read_from<R: Read>(r: &mut R) -> Result<Self, ProtoError> {
        wire::read_json(r)
    }

    /// Serialize a Hello message to a writer.
    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        wire::write_json(w, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_MAX_PAYLOAD_SIZE;

    fn sample_hello() -> Hello {
        Hello {
            mac: "00:11:22:33:44:55".into(),
            host_name: "testhost".into(),
            version: "0.32.0".into(),
            client_name: "Snapclient".into(),
            os: "Linux".into(),
            arch: "x86_64".into(),
            instance: 1,
            id: "00:11:22:33:44:55".into(),
            snap_stream_protocol_version: 2,
            auth: None,
        }
    }

    #[test]
    fn round_trip() {
        let original = sample_hello();
        let mut buf = Vec::new();
        original.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = Hello::read_from(&mut cursor).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn round_trip_with_auth() {
        let mut hello = sample_hello();
        hello.auth = Some(Auth {
            scheme: "Basic".into(),
            param: "dXNlcjpwYXNz".into(),
        });
        let mut buf = Vec::new();
        hello.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = Hello::read_from(&mut cursor).unwrap();
        assert_eq!(hello, decoded);
        assert_eq!(decoded.auth.unwrap().scheme, "Basic");
    }

    #[test]
    fn json_field_names_match_cpp() {
        let hello = sample_hello();
        let json_str = serde_json::to_string(&hello).unwrap();
        // Verify C++ field names are used
        assert!(json_str.contains("\"MAC\""));
        assert!(json_str.contains("\"HostName\""));
        assert!(json_str.contains("\"SnapStreamProtocolVersion\""));
        assert!(json_str.contains("\"ID\""));
        assert!(json_str.contains("\"OS\""));
        // Auth should be absent when None
        assert!(!json_str.contains("\"Auth\""));
    }

    #[test]
    fn deserialize_cpp_json() {
        // JSON as the C++ server would produce
        let json = r#"{"Arch":"x86_64","ClientName":"Snapclient","HostName":"myhost","ID":"aa:bb:cc:dd:ee:ff","Instance":1,"MAC":"aa:bb:cc:dd:ee:ff","OS":"Arch Linux","SnapStreamProtocolVersion":2,"Version":"0.32.0"}"#;
        let hello: Hello = serde_json::from_str(json).unwrap();
        assert_eq!(hello.mac, "aa:bb:cc:dd:ee:ff");
        assert_eq!(hello.snap_stream_protocol_version, 2);
        assert!(hello.auth.is_none());
    }

    #[test]
    fn malformed_json_is_a_json_error_not_io() {
        // A length-prefixed but non-JSON payload must surface as ProtoError::Json,
        // not be mislabeled as an I/O error.
        let mut buf = Vec::new();
        wire::write_string(&mut buf, "{ this is not valid json").unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        match Hello::read_from(&mut cursor) {
            Err(ProtoError::Json(_)) => {}
            other => panic!("expected ProtoError::Json, got {other:?}"),
        }
    }

    #[test]
    fn wire_size_matches_serialized_length() {
        let mut hello = sample_hello();
        hello.auth = Some(Auth {
            scheme: "Basic".into(),
            param: "dXNlcjpwYXNz".into(),
        });
        let mut buf = Vec::new();
        hello.write_to(&mut buf).unwrap();
        assert_eq!(hello.wire_size(), buf.len() as u32);
    }

    #[test]
    fn truncated_wire_payload_is_io_error() {
        // Declared length 20, only 8 bytes available.
        let mut buf = Vec::new();
        buf.extend_from_slice(&20u32.to_le_bytes());
        buf.extend_from_slice(b"{\"MAC\":\"");
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(Hello::read_from(&mut cursor), Err(ProtoError::Io(_))));
    }

    #[test]
    fn oversized_wire_payload_is_payload_too_large() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(DEFAULT_MAX_PAYLOAD_SIZE + 1).to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            Hello::read_from(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn invalid_utf8_wire_payload_is_utf8_error() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&[0xFF, 0xFF]);
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            Hello::read_from(&mut cursor),
            Err(ProtoError::Utf8(_))
        ));
    }

    #[test]
    fn read_from_does_not_consume_trailing_bytes() {
        let hello = sample_hello();
        let mut buf = Vec::new();
        hello.write_to(&mut buf).unwrap();
        buf.extend_from_slice(&[0xAA, 0xBB]);

        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = Hello::read_from(&mut cursor).unwrap();
        assert_eq!(decoded, hello);
        assert_eq!(cursor.position(), hello.wire_size() as u64);

        let mut trailing = [0u8; 1];
        use std::io::Read;
        cursor.read_exact(&mut trailing).unwrap();
        assert_eq!(trailing[0], 0xAA);
    }

    #[test]
    fn write_to_oversized_json_payload_is_payload_too_large() {
        let mut hello = sample_hello();
        hello.client_name = "x".repeat(DEFAULT_MAX_PAYLOAD_SIZE as usize + 1);
        let mut buf = Vec::new();
        assert!(matches!(
            hello.write_to(&mut buf),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn serde_missing_required_field_fails() {
        let json = r#"{"HostName":"myhost","Version":"0.32.0","ClientName":"Snapclient","OS":"Linux","Arch":"x86_64","Instance":1,"ID":"aa:bb","SnapStreamProtocolVersion":2}"#;
        assert!(serde_json::from_str::<Hello>(json).is_err());
    }

    #[test]
    fn serde_unknown_field_is_ignored() {
        let json = r#"{"MAC":"aa:bb:cc:dd:ee:ff","HostName":"myhost","Version":"0.32.0","ClientName":"Snapclient","OS":"Linux","Arch":"x86_64","Instance":1,"ID":"aa:bb","SnapStreamProtocolVersion":2,"Extra":"ignored"}"#;
        let hello: Hello = serde_json::from_str(json).unwrap();
        assert_eq!(hello.mac, "aa:bb:cc:dd:ee:ff");
        assert_eq!(hello.host_name, "myhost");
        assert_eq!(hello.snap_stream_protocol_version, 2);
    }
}

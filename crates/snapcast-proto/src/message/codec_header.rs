//! Codec Header message (type=1).
//!
//! Sent from server to client after the Hello handshake. Contains the
//! codec name and codec-specific header data needed to initialize the decoder.

use std::io::{self, Read, Write};

use crate::message::base::ProtoError;
use crate::message::wire;

/// Codec header payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecHeader {
    /// Codec name (for example `"pcm"`, `"flac"`, `"ogg"`, `"opus"`, `"f32lz4"`).
    ///
    /// This proto layer preserves the raw wire value and does not restrict the
    /// codec namespace; validation/negotiation belongs to higher layers.
    pub codec: String,
    /// Codec-specific header bytes (e.g. FLAC stream header, RIFF header).
    pub payload: Vec<u8>,
}

impl CodecHeader {
    /// Wire size: u32+codec + u32+payload.
    pub fn wire_size(&self) -> u32 {
        wire::string_wire_size(&self.codec) + wire::bytes_wire_size(&self.payload)
    }

    /// Deserialize a codec header from a reader.
    pub fn read_from<R: Read>(r: &mut R) -> Result<Self, ProtoError> {
        let codec = wire::read_string(r)?;
        let payload = wire::read_bytes(r)?;
        Ok(Self { codec, payload })
    }

    /// Deserialize a codec header from a byte slice.
    ///
    /// Reads one codec-header payload from the start of `bytes` and ignores
    /// trailing bytes (for example contiguous following frames).
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ProtoError> {
        let mut cursor = io::Cursor::new(bytes);
        Self::read_from(&mut cursor)
    }

    /// Serialize as length-prefixed codec+payload bytes.
    pub fn to_wire_bytes(&self) -> Result<Vec<u8>, ProtoError> {
        let mut buf = Vec::new();
        wire::write_string(&mut buf, &self.codec)?;
        wire::write_bytes(&mut buf, &self.payload)?;
        Ok(buf)
    }

    /// Serialize a codec header to a writer.
    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        wire::write_string(w, &self.codec)?;
        wire::write_bytes(w, &self.payload)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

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
    fn round_trip_flac() {
        let original = CodecHeader {
            codec: "flac".into(),
            payload: vec![0x66, 0x4C, 0x61, 0x43], // "fLaC" magic
        };
        let mut buf = Vec::new();
        original.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = CodecHeader::read_from(&mut cursor).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn known_bytes_pcm() {
        // codec="pcm" (3 chars), payload=empty
        let expected: Vec<u8> = vec![
            0x03, 0x00, 0x00, 0x00, // codec len = 3
            b'p', b'c', b'm', // "pcm"
            0x00, 0x00, 0x00, 0x00, // payload len = 0
        ];
        let msg = CodecHeader {
            codec: "pcm".into(),
            payload: vec![],
        };
        let mut buf = Vec::new();
        msg.write_to(&mut buf).unwrap();
        assert_eq!(buf, expected);
    }

    #[test]
    fn wire_size() {
        let msg = CodecHeader {
            codec: "opus".into(),
            payload: vec![0; 12],
        };
        // (4+4) + (4+12) = 24
        assert_eq!(msg.wire_size(), 24);
    }

    #[test]
    fn wire_size_matches_serialized_length() {
        let msgs = [
            CodecHeader {
                codec: "pcm".into(),
                payload: vec![],
            },
            CodecHeader {
                codec: "f32lz4".into(),
                payload: vec![1, 2, 3, 4, 5, 6],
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
        let msg = CodecHeader {
            codec: "f32lz4".into(),
            payload: vec![1, 2, 3, 4, 5, 6],
        };
        let mut via_write = Vec::new();
        msg.write_to(&mut via_write).unwrap();
        let via_bytes = msg.to_wire_bytes().unwrap();
        assert_eq!(via_bytes, via_write);
    }

    #[test]
    fn empty_codec_round_trip_is_preserved() {
        let msg = CodecHeader {
            codec: String::new(),
            payload: vec![9, 8, 7],
        };
        let mut buf = Vec::new();
        msg.write_to(&mut buf).unwrap();
        let mut cursor = std::io::Cursor::new(&buf);
        let decoded = CodecHeader::read_from(&mut cursor).unwrap();
        assert_eq!(decoded.codec, "");
        assert_eq!(decoded.payload, vec![9, 8, 7]);
    }

    #[test]
    fn read_from_truncated_codec_string_errors() {
        // Declared codec length 4, but only 2 bytes available.
        let mut buf = Vec::new();
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(b"pc");
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn read_from_invalid_utf8_codec_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&[0xFF, 0xFF]); // invalid UTF-8
        buf.extend_from_slice(&0u32.to_le_bytes()); // empty payload
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::Utf8(_))
        ));
    }

    #[test]
    fn read_from_truncated_payload_errors() {
        // codec="pcm", payload length says 5 but only 2 bytes provided.
        let mut buf = Vec::new();
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(b"pcm");
        buf.extend_from_slice(&5u32.to_le_bytes());
        buf.extend_from_slice(&[0xAA, 0xBB]);
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn read_from_oversized_codec_length_errors() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(DEFAULT_MAX_PAYLOAD_SIZE + 1).to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn read_from_oversized_payload_length_errors() {
        // valid codec "pcm", then oversized payload length.
        let mut buf = Vec::new();
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(b"pcm");
        buf.extend_from_slice(&(DEFAULT_MAX_PAYLOAD_SIZE + 1).to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn write_to_propagates_io_error() {
        let msg = CodecHeader {
            codec: "pcm".into(),
            payload: vec![1, 2, 3],
        };
        let mut writer = FailingWriter;
        assert!(matches!(msg.write_to(&mut writer), Err(ProtoError::Io(_))));
    }

    #[test]
    fn read_from_max_codec_length_then_truncated_body_is_io_error() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&DEFAULT_MAX_PAYLOAD_SIZE.to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn read_from_max_payload_length_then_truncated_body_is_io_error() {
        // valid codec "pcm", then max payload length with missing payload bytes.
        let mut buf = Vec::new();
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(b"pcm");
        buf.extend_from_slice(&DEFAULT_MAX_PAYLOAD_SIZE.to_le_bytes());
        let mut cursor = std::io::Cursor::new(buf);
        assert!(matches!(
            CodecHeader::read_from(&mut cursor),
            Err(ProtoError::Io(_))
        ));
    }

    #[test]
    fn from_slice_accepts_trailing_bytes() {
        let msg = CodecHeader {
            codec: "pcm".into(),
            payload: vec![0xAA, 0xBB, 0xCC],
        };
        let mut buf = msg.to_wire_bytes().unwrap();
        buf.extend_from_slice(&[0x11, 0x22]);
        let decoded = CodecHeader::from_slice(&buf).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn from_slice_short_input_is_io_error() {
        for n in 0..4 {
            let err = CodecHeader::from_slice(&[0u8; 4][..n]).unwrap_err();
            assert!(matches!(err, ProtoError::Io(_)), "n={n}, err={err:?}");
        }
    }
}

//! Message factory — deserialize any typed message from a BaseMessage header + payload bytes.

use std::io::{Cursor, Write};

use crate::DEFAULT_MAX_PAYLOAD_SIZE;
use crate::message::MessageType;
use crate::message::base::{BaseMessage, ProtoError};
use crate::message::client_info::ClientInfo;
use crate::message::codec_header::CodecHeader;
use crate::message::error::Error;
use crate::message::hello::Hello;
use crate::message::server_settings::ServerSettings;
use crate::message::time::Time;
use crate::message::wire_chunk::WireChunk;

/// A deserialized typed message with its base header.
#[derive(Debug)]
pub struct TypedMessage {
    /// The base message header.
    pub base: BaseMessage,
    /// The deserialized typed payload.
    pub payload: MessagePayload,
}

/// The typed payload of a protocol message.
#[derive(Debug)]
pub enum MessagePayload {
    /// Time sync payload.
    Time(Time),
    /// Client hello payload.
    Hello(Hello),
    /// Server settings payload.
    ServerSettings(ServerSettings),
    /// Codec header payload.
    CodecHeader(CodecHeader),
    /// Encoded audio chunk payload.
    WireChunk(WireChunk),
    /// Client info payload.
    ClientInfo(ClientInfo),
    /// Error payload.
    Error(Error),
    /// Stream tags (type 6, deprecated). Raw bytes.
    StreamTags(Vec<u8>),
    /// Custom raw payload (type 9+).
    #[cfg(feature = "custom-protocol")]
    Custom(Vec<u8>),
}

impl MessagePayload {
    fn wire_size(&self) -> u32 {
        match self {
            MessagePayload::Time(_) => Time::SIZE,
            MessagePayload::Hello(m) => m.wire_size(),
            MessagePayload::ServerSettings(m) => m.wire_size(),
            MessagePayload::CodecHeader(m) => m.wire_size(),
            MessagePayload::WireChunk(m) => m.wire_size(),
            MessagePayload::ClientInfo(m) => m.wire_size(),
            MessagePayload::Error(m) => m.wire_size(),
            MessagePayload::StreamTags(data) => data.len() as u32,
            #[cfg(feature = "custom-protocol")]
            MessagePayload::Custom(data) => data.len() as u32,
        }
    }

    fn write_to<W: Write>(&self, w: &mut W) -> Result<(), ProtoError> {
        match self {
            MessagePayload::Time(m) => m.write_to(w),
            MessagePayload::Hello(m) => m.write_to(w),
            MessagePayload::ServerSettings(m) => m.write_to(w),
            MessagePayload::CodecHeader(m) => m.write_to(w),
            MessagePayload::WireChunk(m) => m.write_to(w),
            MessagePayload::ClientInfo(m) => m.write_to(w),
            MessagePayload::Error(m) => m.write_to(w),
            MessagePayload::StreamTags(data) => {
                w.write_all(data)?;
                Ok(())
            }
            #[cfg(feature = "custom-protocol")]
            MessagePayload::Custom(data) => {
                w.write_all(data)?;
                Ok(())
            }
        }
    }
}

/// Deserialize a typed message from a base header and raw payload bytes.
pub fn deserialize(base: BaseMessage, payload: &[u8]) -> Result<TypedMessage, ProtoError> {
    deserialize_impl(base, payload, false)
}

/// Deserialize a typed message from a base header and raw payload bytes.
///
/// Unlike [`deserialize`], this strict variant rejects trailing bytes left
/// unread by the typed decoder.
pub fn deserialize_strict(base: BaseMessage, payload: &[u8]) -> Result<TypedMessage, ProtoError> {
    deserialize_impl(base, payload, true)
}

fn deserialize_impl(
    base: BaseMessage,
    payload: &[u8],
    strict: bool,
) -> Result<TypedMessage, ProtoError> {
    if base.size as usize != payload.len() {
        return Err(ProtoError::PayloadSizeMismatch {
            declared: base.size,
            actual: payload.len(),
        });
    }

    let mut cursor = Cursor::new(payload);
    let mut consumed_all_raw = false;
    let msg = match base.msg_type {
        MessageType::Time => MessagePayload::Time(Time::read_from(&mut cursor)?),
        MessageType::Hello => MessagePayload::Hello(Hello::read_from(&mut cursor)?),
        MessageType::ServerSettings => {
            MessagePayload::ServerSettings(ServerSettings::read_from(&mut cursor)?)
        }
        MessageType::CodecHeader => MessagePayload::CodecHeader(if strict {
            CodecHeader::read_from(&mut cursor)?
        } else {
            CodecHeader::from_slice(payload)?
        }),
        MessageType::WireChunk => MessagePayload::WireChunk(WireChunk::read_from(&mut cursor)?),
        MessageType::ClientInfo => MessagePayload::ClientInfo(if strict {
            ClientInfo::read_from(&mut cursor)?
        } else {
            ClientInfo::from_slice(payload)?
        }),
        MessageType::Error => MessagePayload::Error(if strict {
            Error::read_from(&mut cursor)?
        } else {
            Error::from_slice(payload)?
        }),
        MessageType::StreamTags => {
            consumed_all_raw = true;
            MessagePayload::StreamTags(payload.to_vec())
        }
        MessageType::Base | MessageType::Unknown(_) => {
            consumed_all_raw = true;
            MessagePayload::StreamTags(payload.to_vec())
        }
        #[cfg(feature = "custom-protocol")]
        MessageType::Custom(_) => {
            consumed_all_raw = true;
            MessagePayload::Custom(payload.to_vec())
        }
    };
    if strict {
        let consumed = if consumed_all_raw {
            payload.len()
        } else {
            cursor.position() as usize
        };
        if consumed != payload.len() {
            return Err(ProtoError::TrailingPayloadBytes {
                consumed,
                total: payload.len(),
            });
        }
    }
    Ok(TypedMessage { base, payload: msg })
}

/// Serialize a typed message into a complete wire frame (BaseMessage header + payload).
///
/// The `base` header's `size` field will be set to the payload size.
pub fn serialize(base: &mut BaseMessage, payload: &MessagePayload) -> Result<Vec<u8>, ProtoError> {
    let expected_payload_size = payload.wire_size() as usize;
    if expected_payload_size > DEFAULT_MAX_PAYLOAD_SIZE as usize {
        return Err(ProtoError::PayloadTooLarge {
            len: expected_payload_size,
            max: DEFAULT_MAX_PAYLOAD_SIZE as usize,
        });
    }

    let mut payload_buf = Vec::with_capacity(expected_payload_size);
    payload.write_to(&mut payload_buf)?;
    if payload_buf.len() > DEFAULT_MAX_PAYLOAD_SIZE as usize {
        return Err(ProtoError::PayloadTooLarge {
            len: payload_buf.len(),
            max: DEFAULT_MAX_PAYLOAD_SIZE as usize,
        });
    }
    base.size = payload_buf.len() as u32;

    let mut frame = Vec::with_capacity(BaseMessage::HEADER_SIZE + payload_buf.len());
    base.write_to(&mut frame)?;
    frame.extend_from_slice(&payload_buf);
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Timeval;

    fn make_base(msg_type: MessageType, size: u32) -> BaseMessage {
        BaseMessage {
            msg_type,
            id: 0,
            refers_to: 0,
            sent: Timeval::default(),
            received: Timeval::default(),
            size,
        }
    }

    #[test]
    fn deserialize_time() {
        let payload = [0x00, 0x00, 0x00, 0x00, 0xDC, 0x05, 0x00, 0x00];
        let base = make_base(MessageType::Time, payload.len() as u32);
        let msg = deserialize(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::Time(t) => assert_eq!(t.latency.usec, 1500),
            _ => panic!("expected Time"),
        }
    }

    #[test]
    fn deserialize_server_settings() {
        let json = r#"{"bufferMs":1000,"latency":0,"muted":false,"volume":100}"#;
        let mut payload = Vec::new();
        crate::message::wire::write_string(&mut payload, json).unwrap();
        let base = make_base(MessageType::ServerSettings, payload.len() as u32);
        let msg = deserialize(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::ServerSettings(ss) => {
                assert_eq!(ss.buffer_ms, 1000);
                assert_eq!(ss.volume, 100);
            }
            _ => panic!("expected ServerSettings"),
        }
    }

    #[test]
    fn deserialize_codec_header() {
        let mut payload = Vec::new();
        let ch = CodecHeader {
            codec: "flac".into(),
            payload: vec![0x66, 0x4C, 0x61, 0x43],
        };
        ch.write_to(&mut payload).unwrap();
        let base = make_base(MessageType::CodecHeader, payload.len() as u32);
        let msg = deserialize(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::CodecHeader(c) => {
                assert_eq!(c.codec, "flac");
                assert_eq!(c.payload, vec![0x66, 0x4C, 0x61, 0x43]);
            }
            _ => panic!("expected CodecHeader"),
        }
    }

    #[test]
    fn deserialize_wire_chunk() {
        let mut payload = Vec::new();
        let wc = WireChunk {
            timestamp: Timeval { sec: 1, usec: 0 },
            payload: vec![0xAA, 0xBB],
        };
        wc.write_to(&mut payload).unwrap();
        let base = make_base(MessageType::WireChunk, payload.len() as u32);
        let msg = deserialize(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::WireChunk(w) => {
                assert_eq!(w.timestamp.sec, 1);
                assert_eq!(w.payload, vec![0xAA, 0xBB]);
            }
            _ => panic!("expected WireChunk"),
        }
    }

    #[test]
    fn deserialize_error() {
        let mut payload = Vec::new();
        let err = Error {
            code: 401,
            error: "Unauthorized".into(),
            message: "bad creds".into(),
        };
        err.write_to(&mut payload).unwrap();
        let base = make_base(MessageType::Error, payload.len() as u32);
        let msg = deserialize(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::Error(e) => {
                assert_eq!(e.code, 401);
                assert_eq!(e.error, "Unauthorized");
            }
            _ => panic!("expected Error"),
        }
    }

    #[test]
    fn deserialize_base_type_returns_raw() {
        let base = make_base(MessageType::Base, 0);
        let msg = deserialize(base, &[]).unwrap();
        assert!(matches!(msg.payload, MessagePayload::StreamTags(_)));
    }

    #[test]
    fn deserialize_strict_rejects_trailing_bytes() {
        let mut payload = Vec::new();
        Time {
            latency: Timeval::default(),
        }
        .write_to(&mut payload)
        .unwrap();
        payload.push(0xAA); // trailing garbage
        let base = make_base(MessageType::Time, payload.len() as u32);
        assert!(matches!(
            deserialize_strict(base, &payload),
            Err(ProtoError::TrailingPayloadBytes { .. })
        ));
    }

    #[test]
    fn deserialize_non_strict_allows_trailing_bytes() {
        let mut payload = Vec::new();
        Time {
            latency: Timeval::default(),
        }
        .write_to(&mut payload)
        .unwrap();
        payload.push(0xAA);
        let base = make_base(MessageType::Time, payload.len() as u32);
        assert!(deserialize(base, &payload).is_ok());
    }

    #[test]
    fn deserialize_strict_allows_full_raw_streamtags_payload() {
        let payload = vec![1u8, 2, 3, 4, 5];
        let base = make_base(MessageType::StreamTags, payload.len() as u32);
        let msg = deserialize_strict(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::StreamTags(data) => assert_eq!(data, payload),
            _ => panic!("expected StreamTags"),
        }
    }

    #[test]
    fn deserialize_strict_allows_full_raw_unknown_payload() {
        let payload = vec![0xAAu8, 0xBB, 0xCC];
        let base = make_base(MessageType::Unknown(0xDEAD), payload.len() as u32);
        let msg = deserialize_strict(base, &payload).unwrap();
        match msg.payload {
            MessagePayload::StreamTags(data) => assert_eq!(data, payload),
            _ => panic!("expected StreamTags"),
        }
    }

    #[test]
    fn deserialize_rejects_header_payload_size_mismatch() {
        let payload = [0x00, 0x00, 0x00, 0x00, 0xDC, 0x05, 0x00, 0x00];
        for declared in [
            0u32,
            1,
            (payload.len() as u32).saturating_sub(1),
            payload.len() as u32 + 1,
        ] {
            if declared == payload.len() as u32 {
                continue;
            }
            let base = make_base(MessageType::Time, declared);
            assert!(matches!(
                deserialize(base, &payload),
                Err(ProtoError::PayloadSizeMismatch {
                    declared: d,
                    actual
                }) if d == declared && actual == payload.len()
            ));
        }
    }

    #[test]
    fn deserialize_strict_rejects_header_payload_size_mismatch_before_decode() {
        let payload = [0x00, 0x00, 0x00, 0x00, 0xDC, 0x05, 0x00, 0x00];
        let base = make_base(MessageType::Time, payload.len() as u32 + 4);
        assert!(matches!(
            deserialize_strict(base, &payload),
            Err(ProtoError::PayloadSizeMismatch {
                declared,
                actual
            }) if declared == (payload.len() as u32 + 4) && actual == payload.len()
        ));
    }

    #[test]
    fn serialize_rejects_oversized_payload() {
        let oversized = vec![0u8; DEFAULT_MAX_PAYLOAD_SIZE as usize + 1];
        let mut base = make_base(MessageType::StreamTags, 0);
        assert!(matches!(
            serialize(&mut base, &MessagePayload::StreamTags(oversized)),
            Err(ProtoError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn message_payload_wire_size_matches_serialized_payload_length() {
        let payloads = [
            MessagePayload::Time(Time {
                latency: Timeval { sec: 1, usec: 2 },
            }),
            MessagePayload::Error(Error {
                code: 123,
                error: "e".into(),
                message: "m".into(),
            }),
            MessagePayload::StreamTags(vec![1, 2, 3]),
        ];
        for payload in payloads {
            let mut out = Vec::new();
            payload.write_to(&mut out).unwrap();
            assert_eq!(payload.wire_size() as usize, out.len());
        }
    }

    #[test]
    fn full_frame_round_trip_time() {
        let payload = MessagePayload::Time(Time {
            latency: Timeval {
                sec: 5,
                usec: 999_000,
            },
        });
        let mut base = make_base(MessageType::Time, 0);
        let frame = serialize(&mut base, &payload).unwrap();

        // Deserialize: read header, then payload
        let mut cursor = std::io::Cursor::new(&frame);
        let decoded_base = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(decoded_base.size, Time::SIZE);
        let payload_bytes = &frame[BaseMessage::HEADER_SIZE..];
        let msg = deserialize(decoded_base, payload_bytes).unwrap();
        match msg.payload {
            MessagePayload::Time(t) => {
                assert_eq!(t.latency.sec, 5);
                assert_eq!(t.latency.usec, 999_000);
            }
            _ => panic!("expected Time"),
        }
    }

    #[test]
    fn full_frame_round_trip_error() {
        let payload = MessagePayload::Error(Error {
            code: 403,
            error: "Forbidden".into(),
            message: "not allowed".into(),
        });
        let mut base = make_base(MessageType::Error, 0);
        let frame = serialize(&mut base, &payload).unwrap();

        let mut cursor = std::io::Cursor::new(&frame);
        let decoded_base = BaseMessage::read_from(&mut cursor).unwrap();
        let payload_bytes = &frame[BaseMessage::HEADER_SIZE..];
        let msg = deserialize(decoded_base, payload_bytes).unwrap();
        match msg.payload {
            MessagePayload::Error(e) => {
                assert_eq!(e.code, 403);
                assert_eq!(e.error, "Forbidden");
                assert_eq!(e.message, "not allowed");
            }
            _ => panic!("expected Error"),
        }
    }

    #[test]
    fn serialize_sets_correct_size() {
        let payload = MessagePayload::ClientInfo(ClientInfo {
            volume: 50,
            muted: true,
        });
        let mut base = make_base(MessageType::ClientInfo, 0);
        assert_eq!(base.size, 0);
        let frame = serialize(&mut base, &payload).unwrap();
        // size should now be set
        assert!(base.size > 0);
        assert_eq!(frame.len(), BaseMessage::HEADER_SIZE + base.size as usize);
    }

    #[test]
    fn serialize_preserves_header_type_even_if_payload_variant_differs() {
        // Factory currently treats `base.msg_type` as authoritative and does not
        // enforce variant/type consistency at this layer.
        let payload = MessagePayload::Error(Error {
            code: 500,
            error: "oops".into(),
            message: "mismatch".into(),
        });
        let mut base = make_base(MessageType::Time, 0);
        let frame = serialize(&mut base, &payload).unwrap();
        let mut cursor = std::io::Cursor::new(&frame);
        let header = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(header.msg_type, MessageType::Time);
    }

    #[test]
    fn mismatched_header_type_decodes_as_header_variant_and_strict_rejects_trailing() {
        // This test locks the current contract:
        // - `deserialize` trusts header msg_type and decodes that variant.
        // - `deserialize_strict` rejects the same payload when trailing bytes remain.
        let payload = MessagePayload::Error(Error {
            code: 500,
            error: "oops".into(),
            message: "mismatch".into(),
        });
        let mut base = make_base(MessageType::Time, 0);
        let frame = serialize(&mut base, &payload).unwrap();

        let mut cursor = std::io::Cursor::new(&frame);
        let header = BaseMessage::read_from(&mut cursor).unwrap();
        let body = &frame[BaseMessage::HEADER_SIZE..];

        let non_strict = deserialize(header.clone(), body).unwrap();
        match non_strict.payload {
            MessagePayload::Time(_) => {}
            other => panic!("expected Time, got {other:?}"),
        }

        assert!(matches!(
            deserialize_strict(header, body),
            Err(ProtoError::TrailingPayloadBytes { .. })
        ));
    }

    #[cfg(feature = "custom-protocol")]
    #[test]
    fn round_trip_custom_message() {
        let payload = b"hello custom";
        let mut base = make_base(MessageType::Custom(42), 0);
        let frame = serialize(&mut base, &MessagePayload::Custom(payload.to_vec())).unwrap();

        let mut cursor = std::io::Cursor::new(&frame);
        let header = BaseMessage::read_from(&mut cursor).unwrap();
        assert_eq!(header.msg_type, MessageType::Custom(42));
        assert_eq!(header.size, payload.len() as u32);

        let mut body = vec![0u8; header.size as usize];
        std::io::Read::read_exact(&mut cursor, &mut body).unwrap();
        let msg = deserialize(header, &body).unwrap();
        match msg.payload {
            MessagePayload::Custom(data) => assert_eq!(data, payload),
            _ => panic!("expected Custom"),
        }
    }
}

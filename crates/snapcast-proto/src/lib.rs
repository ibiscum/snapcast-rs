// `deny` (not `forbid`) so the single, audited monotonic-clock FFI in `time`
// can opt in via `#[allow(unsafe_code)]`. All other code remains unsafe-free.
#![deny(unsafe_code)]
#![warn(clippy::redundant_closure)]
#![warn(clippy::implicit_clone)]
#![warn(clippy::uninlined_format_args)]
#![warn(missing_docs)]

//! Snapcast binary protocol implementation.
//!
//! This crate implements the Snapcast binary wire protocol, providing
//! serialization and deserialization for Snapcast protocol message types
//! exchanged between snapclient and snapserver.
//!
//! # Protocol Overview
//!
//! Every message consists of a [`BaseMessage`] header followed by a typed payload.
//! All multi-byte integers are little-endian.
//!
//! See the [protocol documentation](https://github.com/ibiscum/snapcast/blob/develop/doc/binary_protocol.md)
//! for the full specification.

pub mod f32lz4;
pub mod message;
pub mod sample_format;
pub mod status;
pub mod time;
pub mod types;

#[cfg(feature = "custom-protocol")]
pub use message::CustomMessage;
pub use message::MessageType;
pub use message::base::{BaseMessage, ProtoError};
pub use sample_format::SampleFormat;
pub use types::Timeval;

/// Default TCP port for binary protocol (streaming clients).
pub const DEFAULT_STREAM_PORT: u16 = 1704;
/// Default TCP port for JSON-RPC control.
pub const DEFAULT_CONTROL_PORT: u16 = 1705;
/// Default HTTP port for JSON-RPC + Snapweb.
pub const DEFAULT_HTTP_PORT: u16 = 1780;
/// Default WebSocket-over-TLS (WSS) port.
pub const DEFAULT_WSS_PORT: u16 = 1788;
/// Snapcast binary protocol version.
pub const PROTOCOL_VERSION: u32 = 2;
/// Snapcast JSON-RPC control protocol version.
pub const CONTROL_PROTOCOL_VERSION: u32 = 1;
/// Default sample format: 48000 Hz, 16-bit, stereo.
pub const DEFAULT_SAMPLE_FORMAT: SampleFormat = SampleFormat::new(48000, 16, 2);
/// Maximum absolute value of a 24-bit signed integer sample (2^23 - 1).
pub const PCM_24BIT_MAX: f32 = 8_388_607.0;
/// Default sample format string used by config files and command-line defaults.
pub const DEFAULT_SAMPLE_FORMAT_STRING: &str = "48000:16:2";
/// Default playout buffer size in milliseconds.
pub const DEFAULT_BUFFER_MS: u32 = 1000;
/// Default mDNS service type for Snapcast discovery.
pub const DEFAULT_MDNS_SERVICE_TYPE: &str = "_snapcast._tcp.local.";
/// Default client display name.
pub const DEFAULT_CLIENT_NAME: &str = "Snapclient";
/// Default server display name.
pub const DEFAULT_SERVER_NAME: &str = "Snapserver";
/// Default TCP bind address for server listeners.
pub const DEFAULT_BIND_ADDRESS: &str = "0.0.0.0";
/// Maximum accepted binary protocol payload size.
pub const DEFAULT_MAX_PAYLOAD_SIZE: u32 = 2 * 1024 * 1024;
/// Plain TCP streaming transport scheme.
pub const SCHEME_TCP: &str = "tcp";
/// WebSocket streaming transport scheme.
pub const SCHEME_WS: &str = "ws";
/// WebSocket-over-TLS streaming transport scheme.
pub const SCHEME_WSS: &str = "wss";
/// Raw PCM codec name.
pub const CODEC_PCM: &str = "pcm";
/// FLAC codec name.
pub const CODEC_FLAC: &str = "flac";
/// Opus codec name.
pub const CODEC_OPUS: &str = "opus";
/// Ogg/Vorbis codec name as used on the Snapcast wire.
pub const CODEC_OGG: &str = "ogg";
/// Lossless f32 LZ4 codec name.
pub const CODEC_F32LZ4: &str = "f32lz4";
/// Encrypted f32 LZ4 command-line/config alias.
pub const CODEC_F32LZ4_ENCRYPTED_ALIAS: &str = "f32lz4e";

/// Default pre-shared key for f32lz4e (encrypted f32lz4) codec.
///
/// Used when the `f32lz4e` codec is selected without an explicit PSK.
/// Provides transport obfuscation out of the box — not a substitute for
/// real key management in security-sensitive deployments.
pub const DEFAULT_ENCRYPTION_PSK: &str = "snapcast-f32lz4e-default-psk-v1";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_sample_format_string_matches_struct_constant() {
        assert_eq!(DEFAULT_SAMPLE_FORMAT.rate(), 48_000);
        assert_eq!(DEFAULT_SAMPLE_FORMAT.bits(), 16);
        assert_eq!(DEFAULT_SAMPLE_FORMAT.channels(), 2);
        let mut parts = DEFAULT_SAMPLE_FORMAT_STRING.split(':');
        let rate = parts.next().and_then(|v| v.parse::<u32>().ok());
        let bits = parts.next().and_then(|v| v.parse::<u16>().ok());
        let channels = parts.next().and_then(|v| v.parse::<u16>().ok());
        assert_eq!(parts.next(), None);
        assert_eq!(rate, Some(DEFAULT_SAMPLE_FORMAT.rate()));
        assert_eq!(bits, Some(DEFAULT_SAMPLE_FORMAT.bits()));
        assert_eq!(channels, Some(DEFAULT_SAMPLE_FORMAT.channels()));
    }

    #[test]
    fn payload_and_port_defaults_match_expected_contract() {
        assert_eq!(DEFAULT_MAX_PAYLOAD_SIZE, 2 * 1024 * 1024);
        assert_eq!(DEFAULT_STREAM_PORT, 1704);
        assert_eq!(DEFAULT_CONTROL_PORT, 1705);
        assert_eq!(DEFAULT_HTTP_PORT, 1780);
        assert_eq!(DEFAULT_WSS_PORT, 1788);
    }

    #[test]
    fn scheme_and_codec_constants_are_stable() {
        assert_eq!(SCHEME_TCP, "tcp");
        assert_eq!(SCHEME_WS, "ws");
        assert_eq!(SCHEME_WSS, "wss");

        assert_eq!(CODEC_PCM, "pcm");
        assert_eq!(CODEC_FLAC, "flac");
        assert_eq!(CODEC_OPUS, "opus");
        assert_eq!(CODEC_OGG, "ogg");
        assert_eq!(CODEC_F32LZ4, "f32lz4");
        assert_eq!(CODEC_F32LZ4_ENCRYPTED_ALIAS, "f32lz4e");
    }

    #[test]
    fn protocol_and_default_identity_constants_are_stable() {
        assert_eq!(PROTOCOL_VERSION, 2);
        assert_eq!(CONTROL_PROTOCOL_VERSION, 1);
        assert_eq!(DEFAULT_BUFFER_MS, 1000);
        assert_eq!(DEFAULT_BIND_ADDRESS, "0.0.0.0");
        assert_eq!(DEFAULT_MDNS_SERVICE_TYPE, "_snapcast._tcp.local.");
        assert_eq!(DEFAULT_CLIENT_NAME, "Snapclient");
        assert_eq!(DEFAULT_SERVER_NAME, "Snapserver");
        assert_eq!(DEFAULT_ENCRYPTION_PSK, "snapcast-f32lz4e-default-psk-v1");
    }

    #[test]
    fn encrypted_codec_alias_is_distinct_from_plain_codec() {
        assert_ne!(CODEC_F32LZ4, CODEC_F32LZ4_ENCRYPTED_ALIAS);
    }

    #[cfg(feature = "custom-protocol")]
    #[test]
    fn custom_message_export_is_usable_when_feature_enabled() {
        let msg = CustomMessage::new(9, [1u8, 2, 3]);
        assert_eq!(msg.type_id, 9);
        assert_eq!(msg.payload, [1u8, 2, 3]);
    }
}

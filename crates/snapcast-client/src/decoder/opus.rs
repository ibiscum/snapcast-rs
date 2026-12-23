//! Opus decoder using opus-decoder (pure Rust, no C dependencies).
//!
//! The snapserver sends a custom "pseudo header":
//!   4 bytes: ID (0x4F505553 as LE u32)
//!   4 bytes: sample rate (LE u32)
//!   2 bytes: bits per sample (LE u16)
//!   2 bytes: channels (LE u16)

use anyhow::{Result, bail};
use opus_decoder::OpusDecoder as OpusDec;
use snapcast_proto::SampleFormat;
use snapcast_proto::message::codec_header::CodecHeader;

use crate::decoder::Decoder;

const OPUS_ID: u32 = 0x4F50_5553;
const MAX_FRAME_SIZE: usize = 2880;

/// Parse the Opus pseudo header.
fn parse_opus_header(payload: &[u8]) -> Result<SampleFormat> {
    if payload.starts_with(b"OpusHead") {
        if payload.len() < 19 {
            bail!(
                "OpusHead header too small ({} bytes, need >= 19)",
                payload.len()
            );
        }
        let channels = payload[9] as u16;
        let rate = u32::from_le_bytes(payload[12..16].try_into().unwrap());
        if channels == 0 || rate == 0 {
            bail!("invalid OpusHead: rate={rate}, channels={channels}");
        }
        return Ok(SampleFormat::new(rate, 16, channels));
    }

    if payload.len() < 12 {
        bail!(
            "Opus header too small ({} bytes, need >= 12)",
            payload.len()
        );
    }
    let id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
    if id != OPUS_ID {
        bail!("not an Opus header (expected 0x{OPUS_ID:08X}, got 0x{id:08X})");
    }
    let rate = u32::from_le_bytes(payload[4..8].try_into().unwrap());
    let bits = u16::from_le_bytes(payload[8..10].try_into().unwrap());
    let channels = u16::from_le_bytes(payload[10..12].try_into().unwrap());
    if channels == 0 || rate == 0 || bits == 0 {
        bail!("invalid Opus header: rate={rate}, bits={bits}, channels={channels}");
    }
    if bits != 16 {
        bail!("invalid Opus header: expected 16-bit samples, got {bits}");
    }
    Ok(SampleFormat::new(rate, bits, channels))
}

/// Opus audio decoder (pure Rust).
pub struct OpusDecoder {
    decoder: OpusDec,
    sample_format: SampleFormat,
    channels: usize,
    pcm_buf: Vec<i16>,
}

impl Decoder for OpusDecoder {
    fn set_header(&mut self, header: &CodecHeader) -> Result<SampleFormat> {
        let new = create(header)?;
        *self = new;
        Ok(self.sample_format)
    }

    fn decode(&mut self, data: &mut Vec<u8>) -> Result<bool> {
        if data.is_empty() {
            return Ok(false);
        }
        tracing::trace!(codec = "opus", input_bytes = data.len(), "decode");
        let decoded_samples = match self
            .decoder
            .decode(data.as_slice(), &mut self.pcm_buf, false)
        {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!(codec = "opus", error = %e, "decode failed");
                return Ok(false);
            }
        };
        let total_samples = decoded_samples * self.channels;
        data.clear();
        data.reserve(total_samples * 2);
        for &s in &self.pcm_buf[..total_samples] {
            data.extend_from_slice(&s.to_le_bytes());
        }
        Ok(true)
    }
}

/// Create an OpusDecoder from a CodecHeader.
pub fn create(header: &CodecHeader) -> Result<OpusDecoder> {
    let sf = parse_opus_header(&header.payload)?;
    let dec = OpusDec::new(sf.rate(), sf.channels() as usize)
        .map_err(|e| anyhow::anyhow!("failed to create Opus decoder: {e}"))?;
    Ok(OpusDecoder {
        decoder: dec,
        sample_format: sf,
        channels: sf.channels() as usize,
        pcm_buf: vec![0i16; MAX_FRAME_SIZE * sf.channels() as usize],
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn opus_header(rate: u32, bits: u16, channels: u16) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(&OPUS_ID.to_le_bytes());
        h.extend_from_slice(&rate.to_le_bytes());
        h.extend_from_slice(&bits.to_le_bytes());
        h.extend_from_slice(&channels.to_le_bytes());
        h
    }

    fn opus_head(rate: u32, channels: u8) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(b"OpusHead");
        h.push(1);
        h.push(channels);
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(&rate.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.push(0);
        h
    }

    #[test]
    fn parse_header_48000_16_2() {
        let sf = parse_opus_header(&opus_header(48000, 16, 2)).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn parse_opus_head_48000_2() {
        let sf = parse_opus_header(&opus_head(48000, 2)).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn parse_header_too_small() {
        assert!(parse_opus_header(&[0; 8]).is_err());
    }

    #[test]
    fn parse_header_bad_magic() {
        let mut h = opus_header(48000, 16, 2);
        h[0] = 0xFF;
        assert!(parse_opus_header(&h).is_err());
    }

    #[test]
    fn create_decoder_48000_16_2() {
        let header = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        };
        let dec = create(&header);
        assert!(dec.is_ok());
    }

    #[test]
    fn parse_opus_head_zero_channels_fails() {
        assert!(parse_opus_header(&opus_head(48000, 0)).is_err());
    }

    #[test]
    fn parse_opus_head_zero_rate_fails() {
        assert!(parse_opus_header(&opus_head(0, 2)).is_err());
    }

    #[test]
    fn parse_pseudo_header_zero_values_fail() {
        assert!(parse_opus_header(&opus_header(0, 0, 0)).is_err());
    }

    #[test]
    fn parse_pseudo_header_non_16bit_fails() {
        let err = parse_opus_header(&opus_header(48_000, 24, 2)).unwrap_err();
        assert!(err.to_string().contains("expected 16-bit samples"));
    }

    #[test]
    fn parse_opus_head_too_small_fails() {
        let mut h = opus_head(48_000, 2);
        h.truncate(18);
        assert!(parse_opus_header(&h).is_err());
    }

    #[test]
    fn decode_empty_input_returns_false() {
        let header = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        };
        let mut dec = create(&header).unwrap();
        let mut data = Vec::new();
        assert!(!dec.decode(&mut data).unwrap());
    }

    #[test]
    fn decode_invalid_frame_returns_false() {
        let header = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        };
        let mut dec = create(&header).unwrap();
        let mut data = vec![0xFF, 0x00, 0xAA, 0x55];
        let original = data.clone();
        assert!(!dec.decode(&mut data).unwrap());
        assert_eq!(data, original);
    }

    #[test]
    fn output_encoding_defaults_to_pcm_int() {
        let header = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        };
        let dec = create(&header).unwrap();
        assert_eq!(dec.output_encoding(), crate::stream::SampleEncoding::PcmInt);
    }

    #[test]
    fn set_header_reinitializes_format() {
        let header1 = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        };
        let mut dec = create(&header1).unwrap();

        let header2 = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 1),
        };
        let sf = dec.set_header(&header2).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 1);
    }

    #[test]
    fn create_caches_channel_count_and_pcm_capacity() {
        let header = CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        };
        let dec = create(&header).unwrap();
        assert_eq!(dec.channels, 2);
        assert_eq!(dec.pcm_buf.len(), MAX_FRAME_SIZE * 2);
    }

    #[test]
    fn set_header_updates_cached_channel_count() {
        let mut dec = create(&CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 2),
        })
        .unwrap();
        assert_eq!(dec.channels, 2);

        dec.set_header(&CodecHeader {
            codec: "opus".into(),
            payload: opus_header(48000, 16, 1),
        })
        .unwrap();
        assert_eq!(dec.channels, 1);
        assert_eq!(dec.pcm_buf.len(), MAX_FRAME_SIZE);
    }
}

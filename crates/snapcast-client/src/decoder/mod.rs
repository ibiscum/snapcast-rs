//! Audio decoder trait and implementations.

#[cfg(feature = "f32lz4")]
pub mod f32lz4;
pub mod flac;
pub mod null;
pub mod opus;
pub mod vorbis;

use anyhow::{Result, bail};
use snapcast_proto::SampleFormat;
use snapcast_proto::message::codec_header::CodecHeader;

use crate::stream::SampleEncoding;

/// Audio decoder trait — matches the C++ `Decoder` interface.
pub trait Decoder: Send {
    /// Initialize the decoder from a codec header. Returns the sample format.
    fn set_header(&mut self, header: &CodecHeader) -> Result<SampleFormat>;

    /// Decode audio data in-place. Returns true if successful.
    /// For PCM this is a no-op (passthrough).
    fn decode(&mut self, data: &mut Vec<u8>) -> Result<bool>;

    /// Encoding produced by [`decode`](Self::decode).
    fn output_encoding(&self) -> SampleEncoding {
        SampleEncoding::PcmInt
    }
}

/// PCM decoder — passthrough. Parses the RIFF/WAV header to extract sample format.
#[derive(Default)]
pub struct PcmDecoder;

impl PcmDecoder {
    /// Create a new PCM passthrough decoder.
    pub fn new() -> Self {
        Self::default()
    }
}

/// Parse a RIFF/WAV header and return the sample format.
fn parse_riff_header(payload: &[u8]) -> Result<SampleFormat> {
    if payload.len() < 44 {
        bail!("PCM header too small ({} bytes)", payload.len());
    }

    // RIFF header: "RIFF" + size + "WAVE"
    if &payload[0..4] != b"RIFF" || &payload[8..12] != b"WAVE" {
        bail!("not a RIFF/WAVE header");
    }

    let mut pos = 12;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut num_channels: u16 = 0;

    // Walk chunks until we find "fmt " and "data"
    while let Some(chunk_header) = payload[pos..].split_first_chunk::<8>() {
        let chunk_id = &chunk_header.0[..4];
        let chunk_size =
            u32::from_le_bytes(chunk_header.0[4..8].try_into().unwrap()) as usize;
        pos += 8;
        let chunk_end = pos
            .checked_add(chunk_size)
            .ok_or_else(|| anyhow::anyhow!("RIFF chunk size overflow"))?;
        if chunk_end > payload.len() {
            bail!("RIFF chunk is truncated");
        }
        let chunk_body = &payload[pos..chunk_end];

        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                bail!("fmt chunk too small");
            }
            let Some(fmt_body) = chunk_body.split_first_chunk::<16>() else {
                bail!("fmt chunk too small");
            };
            // audio_format: u16 at +0 (skip)
            num_channels = u16::from_le_bytes(fmt_body.0[2..4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(fmt_body.0[4..8].try_into().unwrap());
            // byte_rate: u32 at +8 (skip)
            // block_align: u16 at +12 (skip)
            bits_per_sample = u16::from_le_bytes(fmt_body.0[14..16].try_into().unwrap());
        } else if chunk_id == b"data" {
            break;
        }
        pos = chunk_end;
        if !chunk_size.is_multiple_of(2) {
            if pos >= payload.len() {
                bail!("RIFF chunk padding byte is missing");
            }
            pos += 1;
        }
    }

    if sample_rate == 0 {
        bail!("sample format not found in RIFF header");
    }
    if num_channels == 0 {
        bail!("invalid RIFF header: channels must be nonzero");
    }
    if bits_per_sample == 0 {
        bail!("invalid RIFF header: bits-per-sample must be nonzero");
    }

    Ok(SampleFormat::new(
        sample_rate,
        bits_per_sample,
        num_channels,
    ))
}

impl Decoder for PcmDecoder {
    fn set_header(&mut self, header: &CodecHeader) -> Result<SampleFormat> {
        tracing::trace!(
            codec = "pcm",
            payload_len = header.payload.len(),
            "set_header"
        );
        parse_riff_header(&header.payload)
    }

    fn decode(&mut self, _data: &mut Vec<u8>) -> Result<bool> {
        // PCM is passthrough — no decoding needed
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal valid 44-byte WAV header for 48000:16:2
    fn wav_header_48000_16_2() -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes()); // file size (don't care)
        h.extend_from_slice(b"WAVE");
        // fmt chunk
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes()); // chunk size
        h.extend_from_slice(&1u16.to_le_bytes()); // PCM format
        h.extend_from_slice(&2u16.to_le_bytes()); // channels
        h.extend_from_slice(&48000u32.to_le_bytes()); // sample rate
        h.extend_from_slice(&192000u32.to_le_bytes()); // byte rate
        h.extend_from_slice(&4u16.to_le_bytes()); // block align
        h.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        // data chunk
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes()); // data size
        h
    }

    #[test]
    fn parse_wav_header() {
        let header = CodecHeader {
            codec: "pcm".into(),
            payload: wav_header_48000_16_2(),
        };
        let mut dec = PcmDecoder::new();
        let sf = dec.set_header(&header).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn parse_wav_header_44100_24_2() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        h.extend_from_slice(&44100u32.to_le_bytes());
        h.extend_from_slice(&264600u32.to_le_bytes());
        h.extend_from_slice(&6u16.to_le_bytes());
        h.extend_from_slice(&24u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes());

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        let sf = dec.set_header(&header).unwrap();
        assert_eq!(sf.rate(), 44100);
        assert_eq!(sf.bits(), 24);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn too_small_header_fails() {
        let header = CodecHeader {
            codec: "pcm".into(),
            payload: vec![0; 10],
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn not_riff_fails() {
        let mut h = vec![0u8; 44];
        h[0..4].copy_from_slice(b"NOPE");
        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn decode_is_passthrough() {
        let mut dec = PcmDecoder::new();
        let mut data = vec![0xAA, 0xBB, 0xCC];
        assert!(dec.decode(&mut data).unwrap());
        assert_eq!(data, vec![0xAA, 0xBB, 0xCC]);
    }

    #[test]
    fn output_encoding_defaults_to_pcm_int() {
        let dec = PcmDecoder::new();
        assert_eq!(dec.output_encoding(), SampleEncoding::PcmInt);
    }

    #[test]
    fn missing_fmt_chunk_in_riff_fails() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.resize(44, 0);

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn fmt_chunk_too_small_in_payload_fails() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"JUNK");
        h.extend_from_slice(&20u32.to_le_bytes());
        h.extend_from_slice(&[0u8; 20]);
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&[0u8; 7]); // intentionally < 16 bytes of fmt body
        h.resize(55, 0);

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn fmt_chunk_declared_smaller_than_minimum_fails() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&12u32.to_le_bytes()); // less than required PCM fmt minimum
        h.extend_from_slice(&[0u8; 12]);
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&[0u8; 8]);

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn odd_sized_chunk_with_padding_is_parsed_correctly() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"JUNK");
        h.extend_from_slice(&1u32.to_le_bytes()); // odd-sized chunk
        h.push(0xAA); // payload
        h.push(0x00); // required RIFF padding byte
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        h.extend_from_slice(&48000u32.to_le_bytes());
        h.extend_from_slice(&192000u32.to_le_bytes());
        h.extend_from_slice(&4u16.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes());

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        let sf = dec.set_header(&header).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn odd_sized_chunk_without_padding_byte_fails() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes()); // PCM format
        h.extend_from_slice(&2u16.to_le_bytes()); // channels
        h.extend_from_slice(&48000u32.to_le_bytes()); // sample rate
        h.extend_from_slice(&192000u32.to_le_bytes()); // byte rate
        h.extend_from_slice(&4u16.to_le_bytes()); // block align
        h.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        h.extend_from_slice(b"JUNK");
        h.extend_from_slice(&1u32.to_le_bytes()); // odd-sized chunk
        h.push(0xAA); // payload
        // Missing required RIFF padding byte here.

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        let err = dec.set_header(&header).unwrap_err();
        assert!(err.to_string().contains("padding byte is missing"));
    }

    #[test]
    fn oversized_unknown_chunk_size_fails_without_panic() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"JUNK");
        h.extend_from_slice(&u32::MAX.to_le_bytes());
        h.resize(44, 0);

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn zero_channels_or_bits_fail() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes()); // PCM format
        h.extend_from_slice(&0u16.to_le_bytes()); // channels
        h.extend_from_slice(&48000u32.to_le_bytes()); // sample rate
        h.extend_from_slice(&0u32.to_le_bytes()); // byte rate
        h.extend_from_slice(&0u16.to_le_bytes()); // block align
        h.extend_from_slice(&0u16.to_le_bytes()); // bits per sample
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes());

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        assert!(dec.set_header(&header).is_err());
    }

    #[test]
    fn trailing_partial_chunk_header_is_ignored_after_valid_fmt() {
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&20u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes()); // PCM format
        h.extend_from_slice(&2u16.to_le_bytes()); // channels
        h.extend_from_slice(&48000u32.to_le_bytes()); // sample rate
        h.extend_from_slice(&192000u32.to_le_bytes()); // byte rate
        h.extend_from_slice(&4u16.to_le_bytes()); // block align
        h.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        h.extend_from_slice(&[0u8; 4]); // extra fmt bytes
        h.extend_from_slice(b"JUNK"); // trailing partial chunk header (missing size bytes)

        let header = CodecHeader {
            codec: "pcm".into(),
            payload: h,
        };
        let mut dec = PcmDecoder::new();
        let sf = dec.set_header(&header).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 2);
    }
}

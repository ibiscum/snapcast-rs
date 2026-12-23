//! FLAC encoder using [`rusty_flac`] — pure Rust backend with wider format support.
//!
//! This backend is feature-gated and intended for evaluation/integration work.
//! It keeps the same wire contract as the default FLAC encoder: emit one FLAC
//! header (`fLaC` + STREAMINFO) once and then raw FLAC frames per chunk.

use anyhow::{Result, anyhow, bail};
use rusty_flac::Encoder as RustyFlac;
use snapcast_proto::SampleFormat;

use super::{EncodedChunk, Encoder};
use crate::AudioData;

/// Keep the same frame cadence used by existing server FLAC paths.
const BLOCK_SIZE: u32 = 1152;

pub struct FlacRustyEncoder {
    format: SampleFormat,
    enc: RustyFlac,
    header: Vec<u8>,
    warned: bool,
}

impl FlacRustyEncoder {
    /// `options`: optional compression level `0..=8` (empty = default).
    pub fn new(format: SampleFormat, options: &str) -> Result<Self> {
        let bits = format.bits() as u32;
        if bits != 16 && bits != 24 && bits != 32 {
            bail!(
                "rusty_flac backend currently supports 16-, 24-, or 32-bit input, got {bits}-bit"
            );
        }

        let mut enc = RustyFlac::new(format.rate(), format.channels() as u32, bits)
            .map_err(|e| anyhow!("rusty_flac init failed: {e}"))?;

        enc.set_block_size(BLOCK_SIZE)
            .map_err(|e| anyhow!("rusty_flac block size config failed: {e}"))?;

        if !options.is_empty() {
            let level: u32 = options
                .parse()
                .map_err(|_| anyhow!("invalid FLAC compression level: {options}"))?;
            if level > 8 {
                bail!("FLAC compression level must be 0-8, got {level}");
            }
            enc.set_compression_level(level);
        }

        let header = enc.stream_info_placeholder().stream_header();
        tracing::info!(
            rate = format.rate(),
            channels = format.channels(),
            bits = format.bits(),
            block_size = BLOCK_SIZE,
            header_bytes = header.len(),
            "FLAC streaming encoder initialized (pure Rust, rusty_flac)"
        );

        Ok(Self {
            format,
            enc,
            header,
            warned: false,
        })
    }

    fn pcm_to_i32(&self, pcm: &[u8]) -> Result<Vec<i32>> {
        let sample_size = self.format.sample_size() as usize;
        if sample_size == 0 {
            bail!("invalid sample size: 0 bytes");
        }
        let frame_size = sample_size * self.format.channels() as usize;
        let aligned = pcm.len() - pcm.len() % frame_size.max(1);
        let pcm = &pcm[..aligned];

        let mut out = Vec::with_capacity(pcm.len() / sample_size);
        match sample_size {
            2 => {
                for c in pcm.as_chunks::<2>().0 {
                    out.push(i16::from_le_bytes([c[0], c[1]]) as i32);
                }
            }
            4 => {
                for c in pcm.as_chunks::<4>().0 {
                    out.push(i32::from_le_bytes([c[0], c[1], c[2], c[3]]));
                }
            }
            other => bail!("unsupported sample size: {other}"),
        }
        Ok(out)
    }
}

impl Encoder for FlacRustyEncoder {
    fn name(&self) -> &str {
        snapcast_proto::CODEC_FLAC
    }

    fn header(&self) -> &[u8] {
        &self.header
    }

    fn encode(&mut self, input: &AudioData) -> Result<EncodedChunk> {
        let pcm = match input {
            AudioData::Pcm(data) => std::borrow::Cow::Borrowed(data.as_slice()),
            AudioData::F32(samples) => {
                if !self.warned {
                    self.warned = true;
                    tracing::warn!(
                        codec = "flac",
                        backend = "rusty_flac",
                        bits = self.format.bits(),
                        "F32 input requires quantization — consider f32lz4 for lossless path"
                    );
                }
                std::borrow::Cow::Owned(super::f32_to_pcm(samples, self.format.bits())?)
            }
        };

        let samples = self.pcm_to_i32(&pcm)?;
        self.enc
            .push_interleaved(&samples)
            .map_err(|e| anyhow!("rusty_flac push failed: {e}"))?;

        let mut out = Vec::new();
        for frame in self.enc.take_frames() {
            out.extend_from_slice(&frame.data);
        }
        Ok(EncodedChunk { data: out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_starts_with_flac() {
        let fmt = SampleFormat::new(48000, 16, 2);
        let enc = FlacRustyEncoder::new(fmt, "").unwrap();
        assert_eq!(&enc.header()[..4], b"fLaC");
    }

    #[test]
    fn invalid_compression_level_rejected() {
        let fmt = SampleFormat::new(48000, 16, 2);
        assert!(FlacRustyEncoder::new(fmt, "9").is_err());
        assert!(FlacRustyEncoder::new(fmt, "abc").is_err());
        assert!(FlacRustyEncoder::new(fmt, "0").is_ok());
        assert!(FlacRustyEncoder::new(fmt, "8").is_ok());
        assert!(FlacRustyEncoder::new(fmt, "").is_ok());
    }

    #[test]
    fn supports_32bit_and_high_rate() {
        assert!(FlacRustyEncoder::new(SampleFormat::new(192000, 32, 2), "").is_ok());
    }

    #[test]
    fn encode_produces_frames() {
        let fmt = SampleFormat::new(48000, 16, 2);
        let mut enc = FlacRustyEncoder::new(fmt, "").unwrap();
        // 960 frames/chunk -> needs buffering up to 1152.
        let mut total = 0;
        let mut saw_frame = false;
        for _ in 0..10 {
            let pcm = vec![0u8; 960 * 4];
            let result = enc.encode(&AudioData::Pcm(pcm)).unwrap();
            if !result.data.is_empty() {
                saw_frame = true;
                assert_eq!(result.data[0], 0xFF);
            }
            total += result.data.len();
        }
        assert!(saw_frame);
        assert!(total > 0);
    }
}

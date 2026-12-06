//! PCM encoder — byte passthrough for PCM input, with WAV header metadata.

use anyhow::{Result, bail};
use snapcast_proto::SampleFormat;

use super::{EncodedChunk, Encoder};
use crate::AudioData;

/// PCM encoder.
///
/// - `AudioData::Pcm` is forwarded byte-for-byte.
/// - `AudioData::F32` is quantized to the configured PCM bit depth.
/// - Header is a 44-byte WAV header suitable for streaming.
pub struct PcmEncoder {
    format: SampleFormat,
    header: Vec<u8>,
    warned: bool,
}

impl PcmEncoder {
    /// Create a new PCM encoder for the given sample format.
    pub fn new(format: SampleFormat) -> Result<Self> {
        let header = build_wav_header(format)?;
        Ok(Self {
            format,
            header,
            warned: false,
        })
    }
}

impl Encoder for PcmEncoder {
    fn name(&self) -> &str {
        snapcast_proto::CODEC_PCM
    }

    fn header(&self) -> &[u8] {
        &self.header
    }

    fn encode(&mut self, input: &AudioData) -> Result<EncodedChunk> {
        let data = match input {
            AudioData::Pcm(pcm) => pcm.clone(),
            AudioData::F32(samples) => {
                if !self.warned {
                    self.warned = true;
                    tracing::warn!(
                        codec = "pcm",
                        bits = self.format.bits(),
                        "F32 input → {}-bit PCM quantization",
                        self.format.bits()
                    );
                }
                super::f32_to_pcm(samples, self.format.bits())?
            }
        };
        Ok(EncodedChunk { data })
    }
}

fn build_wav_header(fmt: SampleFormat) -> Result<Vec<u8>> {
    let mut h = vec![0u8; 44];
    let channels = fmt.channels();
    let rate = fmt.rate();
    let bits = fmt.bits();
    if channels == 0 {
        bail!("PCM WAV header requires non-zero channel count");
    }
    let sample_size = fmt.sample_size();
    if sample_size == 0 {
        bail!("PCM WAV header requires non-zero sample size");
    }

    let block_align_u32 = u32::from(channels) * u32::from(sample_size);
    let block_align = u16::try_from(block_align_u32)
        .map_err(|_| anyhow::anyhow!("PCM WAV block alignment overflow: {block_align_u32}"))?;
    let byte_rate = rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| anyhow::anyhow!("PCM WAV byte-rate overflow: rate={rate}, block_align={block_align}"))?;

    h[0..4].copy_from_slice(b"RIFF");
    // Streaming header: unknown total file/data sizes stay at WAV sentinels.
    h[4..8].copy_from_slice(&36u32.to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&bits.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&0u32.to_le_bytes());
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_passthrough() {
        let fmt = SampleFormat::new(48000, 16, 2);
        let mut enc = PcmEncoder::new(fmt).unwrap();
        assert_eq!(enc.name(), "pcm");
        assert_eq!(enc.header().len(), 44);
        assert_eq!(&enc.header()[0..4], b"RIFF");

        let pcm = vec![0u8; 960 * 4];
        let result = enc.encode(&AudioData::Pcm(pcm.clone())).unwrap();
        assert_eq!(result.data, pcm);
    }

    #[test]
    fn f32_converts_to_pcm() {
        let fmt = SampleFormat::new(48000, 16, 2);
        let mut enc = PcmEncoder::new(fmt).unwrap();
        let samples = vec![0.0f32; 960];
        let result = enc.encode(&AudioData::F32(samples)).unwrap();
        assert_eq!(result.data.len(), 960 * 2); // 16-bit = 2 bytes/sample
    }

    #[test]
    fn wav_header_uses_padded_24_bit_alignment() {
        let fmt = SampleFormat::new(48000, 24, 2);
        let enc = PcmEncoder::new(fmt).unwrap();
        let block_align = u16::from_le_bytes([enc.header()[32], enc.header()[33]]);
        let byte_rate = u32::from_le_bytes([
            enc.header()[28],
            enc.header()[29],
            enc.header()[30],
            enc.header()[31],
        ]);
        assert_eq!(block_align, 8);
        assert_eq!(byte_rate, 48000 * 8);
    }

    #[test]
    fn wav_header_fields_match_sample_format() {
        let fmt = SampleFormat::new(44_100, 16, 2);
        let enc = PcmEncoder::new(fmt).unwrap();
        let h = enc.header();

        // RIFF/WAVE/fmt/data tags.
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(&h[8..12], b"WAVE");
        assert_eq!(&h[12..16], b"fmt ");
        assert_eq!(&h[36..40], b"data");

        // PCM format fields.
        assert_eq!(u16::from_le_bytes([h[20], h[21]]), 1); // PCM
        assert_eq!(u16::from_le_bytes([h[22], h[23]]), 2); // channels
        assert_eq!(u32::from_le_bytes([h[24], h[25], h[26], h[27]]), 44_100); // rate
        assert_eq!(u16::from_le_bytes([h[34], h[35]]), 16); // bits
        assert_eq!(u16::from_le_bytes([h[32], h[33]]), 4); // block align
        assert_eq!(u32::from_le_bytes([h[28], h[29], h[30], h[31]]), 44_100 * 4); // byte rate
    }

    #[test]
    fn wav_header_uses_streaming_size_sentinels() {
        let fmt = SampleFormat::new(48_000, 16, 2);
        let enc = PcmEncoder::new(fmt).unwrap();
        let h = enc.header();
        assert_eq!(u32::from_le_bytes([h[4], h[5], h[6], h[7]]), 36);
        assert_eq!(u32::from_le_bytes([h[40], h[41], h[42], h[43]]), 0);
    }

    #[test]
    fn pcm_passthrough_preserves_arbitrary_length_bytes() {
        let fmt = SampleFormat::new(48_000, 16, 2);
        let mut enc = PcmEncoder::new(fmt).unwrap();
        let pcm = vec![0xAA, 0xBB, 0xCC, 0xDD, 0xEE];
        let out = enc.encode(&AudioData::Pcm(pcm.clone())).unwrap();
        assert_eq!(out.data, pcm);
    }

    #[test]
    fn f32_input_with_unsupported_bits_returns_error() {
        let fmt = SampleFormat::new(48_000, 20, 2);
        let mut enc = PcmEncoder::new(fmt).unwrap();
        let err = match enc.encode(&AudioData::F32(vec![0.0, 1.0])) {
            Ok(_) => panic!("expected unsupported bit-depth error"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("unsupported PCM bit depth"));
    }

    #[test]
    fn new_rejects_zero_channel_or_zero_sample_size_formats() {
        assert!(PcmEncoder::new(SampleFormat::new(48_000, 16, 0)).is_err());
        assert!(PcmEncoder::new(SampleFormat::new(48_000, 0, 2)).is_err());
    }

    #[test]
    fn new_rejects_block_align_overflow() {
        // 24-bit is padded to 4 bytes, so this channel count overflows u16
        // block_align.
        let fmt = SampleFormat::new(48_000, 24, 20_000);
        let err = match PcmEncoder::new(fmt) {
            Ok(_) => panic!("expected block alignment overflow error"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("block alignment overflow"));
    }
}

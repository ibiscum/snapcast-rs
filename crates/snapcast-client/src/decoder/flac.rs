//! FLAC decoder using flac-codec.
//!
//! The snapserver sends a FLAC stream header (fLaC + STREAMINFO) as the CodecHeader,
//! then one or more concatenated raw FLAC frames as WireChunk payloads.

use anyhow::{Result, bail};
use flac_codec::byteorder::LittleEndian;
use flac_codec::decode::FlacByteReader;
use snapcast_proto::SampleFormat;
use snapcast_proto::message::codec_header::CodecHeader;
use std::io::{Cursor, Read};

use crate::decoder::Decoder;
use crate::stream::SampleEncoding;

/// Parse FLAC STREAMINFO from a codec header payload.
///
/// Layout: "fLaC" (4) + block_header (4) + STREAMINFO (34)
/// STREAMINFO bytes 10-13 contain: sample_rate (20 bits) | channels-1 (3 bits) | bps-1 (5 bits)
fn parse_streaminfo(payload: &[u8]) -> Result<SampleFormat> {
    if payload.len() < 42 {
        bail!(
            "FLAC header too small ({} bytes, need >= 42)",
            payload.len()
        );
    }
    if &payload[0..4] != b"fLaC" {
        bail!("not a FLAC header (missing fLaC magic)");
    }
    let block_header = &payload[4..8];
    let block_type = block_header[0] & 0x7F;
    if block_type != 0 {
        bail!("first FLAC metadata block is not STREAMINFO");
    }
    let streaminfo_len =
        u32::from_be_bytes([0, block_header[1], block_header[2], block_header[3]]) as usize;
    if streaminfo_len != 34 {
        bail!("invalid FLAC STREAMINFO length: expected 34, got {streaminfo_len}");
    }
    if payload.len() < 8 + streaminfo_len {
        bail!("FLAC STREAMINFO block truncated");
    }

    // STREAMINFO starts at offset 8 (after 4-byte magic + 4-byte block header)
    let si = &payload[8..8 + streaminfo_len];

    // Bytes 10-13 of STREAMINFO (offsets 10..14 from si start):
    // 20 bits sample rate | 3 bits (channels-1) | 5 bits (bps-1) | 36 bits total samples
    let b10 = si[10] as u32;
    let b11 = si[11] as u32;
    let b12 = si[12] as u32;

    let sample_rate = (b10 << 12) | (b11 << 4) | (b12 >> 4);
    let channels = ((b12 >> 1) & 0x07) + 1;
    let bits_per_sample = (((b12 & 0x01) << 4) | (si[13] as u32 >> 4)) + 1;
    if sample_rate == 0 {
        bail!("invalid FLAC STREAMINFO: sample rate must be nonzero");
    }
    if !(4..=32).contains(&bits_per_sample) {
        bail!("invalid FLAC STREAMINFO: bits per sample must be in 4..=32");
    }

    Ok(SampleFormat::new(
        sample_rate,
        bits_per_sample as u16,
        channels as u16,
    ))
}

fn sample_scale(bits_per_sample: u32) -> Result<f32> {
    if bits_per_sample == 0 || bits_per_sample > 32 {
        bail!("invalid bits_per_sample in FLAC frame: {bits_per_sample}");
    }

    if bits_per_sample == 32 {
        return Ok(1.0 / i32::MAX as f32);
    }

    let denom = ((1_i64 << (bits_per_sample - 1)) - 1) as f32;
    Ok(1.0 / denom)
}

fn pcm_to_f32_into(pcm: &[u8], bits_per_sample: u32, out: &mut Vec<u8>) -> Result<()> {
    let scale = sample_scale(bits_per_sample)
        .map_err(|_| anyhow::anyhow!("invalid bits_per_sample in FLAC stream: {bits_per_sample}"))?;
    let bytes_per_sample = bits_per_sample.div_ceil(8) as usize;
    let sample_count = pcm.len() / bytes_per_sample;
    out.resize(sample_count * 4, 0);
    match bytes_per_sample {
        2 => {
            for (sample, out_sample) in pcm.chunks_exact(2).zip(out.chunks_exact_mut(4)) {
                let value = i16::from_le_bytes([sample[0], sample[1]]) as i32;
                out_sample.copy_from_slice(&((value as f32) * scale).to_le_bytes());
            }
        }
        3 => {
            for (sample, out_sample) in pcm.chunks_exact(3).zip(out.chunks_exact_mut(4)) {
                let sign = if (sample[2] & 0x80) != 0 { 0xFF } else { 0x00 };
                let value = i32::from_le_bytes([sample[0], sample[1], sample[2], sign]);
                out_sample.copy_from_slice(&((value as f32) * scale).to_le_bytes());
            }
        }
        4 => {
            for (sample, out_sample) in pcm.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
                let value = i32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                out_sample.copy_from_slice(&((value as f32) * scale).to_le_bytes());
            }
        }
        _ => {
            for (sample, out_sample) in pcm
                .chunks_exact(bytes_per_sample)
                .zip(out.chunks_exact_mut(4))
            {
                let mut value = 0i32;
                for (i, &b) in sample.iter().enumerate() {
                    value |= (b as i32) << (8 * i);
                }
                let storage_bits = (bytes_per_sample * 8) as u32;
                if storage_bits < 32 && (value & (1 << (storage_bits - 1))) != 0 {
                    value |= !((1 << storage_bits) - 1);
                }
                out_sample.copy_from_slice(&((value as f32) * scale).to_le_bytes());
            }
        }
    }
    Ok(())
}

/// FLAC audio decoder using flac-codec.
pub struct FlacDecoder {
    sample_format: SampleFormat,
    source_header: Vec<u8>,
    source_bits: u32,
    decode_input_scratch: Vec<u8>,
    pcm_scratch: Vec<u8>,
}

impl FlacDecoder {
    fn new_from_header_payload(header_payload: &[u8]) -> Result<Self> {
        let sf = parse_streaminfo(header_payload)?;
        // Report 32-bit because we output f32 samples regardless of source bit depth.
        let output_format = SampleFormat::new(sf.rate(), 32, sf.channels());
        Ok(Self {
            sample_format: output_format,
            source_header: header_payload.to_vec(),
            source_bits: sf.bits().into(),
            decode_input_scratch: Vec::new(),
            pcm_scratch: Vec::new(),
        })
    }
}

impl Decoder for FlacDecoder {
    fn set_header(&mut self, header: &CodecHeader) -> Result<SampleFormat> {
        tracing::trace!(
            codec = "flac",
            payload_len = header.payload.len(),
            "set_header"
        );
        *self = Self::new_from_header_payload(&header.payload)?;
        Ok(self.sample_format)
    }

    fn decode(&mut self, data: &mut Vec<u8>) -> Result<bool> {
        if data.is_empty() {
            return Ok(false);
        }

        tracing::trace!(codec = "flac", input_bytes = data.len(), "decode");

        let input: &[u8] = if data.starts_with(b"fLaC") {
            data.as_slice()
        } else {
            self.decode_input_scratch.clear();
            self.decode_input_scratch
                .reserve(self.source_header.len() + data.len());
            self.decode_input_scratch
                .extend_from_slice(&self.source_header);
            self.decode_input_scratch.extend_from_slice(data);
            self.decode_input_scratch.as_slice()
        };
        let cursor = Cursor::new(input);
        let mut reader = match FlacByteReader::<_, LittleEndian>::new(cursor) {
            Ok(reader) => reader,
            Err(error) => {
                tracing::warn!(codec = "flac", error = %error, "decode failed for FLAC chunk");
                return Ok(false);
            }
        };
        self.pcm_scratch.clear();
        if let Err(error) = reader.read_to_end(&mut self.pcm_scratch) {
            tracing::warn!(codec = "flac", error = %error, "decode failed for FLAC chunk");
            return Ok(false);
        }
        if self.pcm_scratch.is_empty() {
            return Ok(false);
        }
        pcm_to_f32_into(&self.pcm_scratch, self.source_bits, data)?;
        Ok(true)
    }

    fn output_encoding(&self) -> SampleEncoding {
        SampleEncoding::Float32
    }
}

/// Create a FlacDecoder from a CodecHeader (convenience for factory use).
pub fn create(header: &CodecHeader) -> Result<FlacDecoder> {
    FlacDecoder::new_from_header_payload(&header.payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flac_codec::encode::{FlacStreamWriter, Options};
    use rusty_flac::Encoder as RustyFlacEncoder;

    /// Build a minimal valid FLAC header: fLaC + STREAMINFO block
    /// for 44100 Hz, 16-bit, 2 channels
    fn flac_header_44100_16_2() -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(b"fLaC");
        // Block header: type=0 (STREAMINFO), last=1 → 0x80, length=34
        h.push(0x80);
        h.extend_from_slice(&[0x00, 0x00, 0x22]); // length = 34

        // STREAMINFO (34 bytes), all multi-byte fields are BIG-endian:
        h.extend_from_slice(&[0x00, 0x10]); // min block size = 16
        h.extend_from_slice(&[0x10, 0x00]); // max block size = 4096
        h.extend_from_slice(&[0x00, 0x00, 0x00]); // min frame size
        h.extend_from_slice(&[0x00, 0x00, 0x00]); // max frame size

        // Bytes 10-13: sample_rate(20) | channels-1(3) | bps-1(5) | total_samples high 4 bits
        // 44100 = 0xAC44
        // byte10 = 0xAC44 >> 12 = 0x0A
        // byte11 = (0xAC44 >> 4) & 0xFF = 0xC4
        // byte12 = ((0xAC44 & 0x0F) << 4) | ((2-1) << 1) | ((16-1) >> 4)
        //        = (0x04 << 4) | (1 << 1) | (15 >> 4) = 0x40 | 0x02 | 0x00 = 0x42
        // byte13 = ((16-1) & 0x0F) << 4 = 0xF0
        h.push(0x0A);
        h.push(0xC4);
        h.push(0x42);
        h.push(0xF0);

        // Remaining 4 bytes of total_samples + 16 bytes MD5
        h.extend_from_slice(&[0; 20]);

        assert_eq!(h.len(), 42);
        h
    }

    fn flac_header_48000_32_2() -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(b"fLaC");
        h.push(0x80);
        h.extend_from_slice(&[0x00, 0x00, 0x22]);
        h.extend_from_slice(&[0x10, 0x00]);
        h.extend_from_slice(&[0x10, 0x00]);
        h.extend_from_slice(&[0; 6]);
        h.push(0x0B);
        h.push(0xB8);
        h.push(0x03);
        h.push(0xF0);
        h.extend_from_slice(&[0; 20]);
        h
    }

    fn encode_flac_frames(rate: u32, channels: u8, bits: u32, samples: &[i32]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut writer = FlacStreamWriter::new(&mut out, Options::default());
        writer.write(rate, channels, bits, samples).unwrap();
        out
    }

    fn bytes_to_f32(data: &[u8]) -> Vec<f32> {
        data.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect()
    }

    #[test]
    fn parse_streaminfo_44100_16_2() {
        let payload = flac_header_44100_16_2();
        let sf = parse_streaminfo(&payload).unwrap();
        assert_eq!(sf.rate(), 44100);
        assert_eq!(sf.bits(), 16);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn parse_streaminfo_48000_24_2() {
        let mut h = Vec::new();
        h.extend_from_slice(b"fLaC");
        h.push(0x80);
        h.extend_from_slice(&[0x00, 0x00, 0x22]);
        h.extend_from_slice(&[0x10, 0x00]); // min block
        h.extend_from_slice(&[0x10, 0x00]); // max block
        h.extend_from_slice(&[0; 6]); // frame sizes

        // 48000 = 0xBB80
        // byte10 = 0x0B, byte11 = 0xB8, byte12 = 0x02 | (1<<1) | (23>>4) = 0x02|0x02|0x01 = 0x03
        // Wait: channels-1=1, bps-1=23
        // byte12 = (0x00 << 4) | (1 << 1) | (23 >> 4) = 0x00 | 0x02 | 0x01 = 0x03
        // byte13 = (23 & 0x0F) << 4 = 0x70
        h.push(0x0B);
        h.push(0xB8);
        h.push(0x03);
        h.push(0x70);
        h.extend_from_slice(&[0; 20]);

        let sf = parse_streaminfo(&h).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 24);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn parse_streaminfo_48000_32_2() {
        let sf = parse_streaminfo(&flac_header_48000_32_2()).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 32);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn parse_streaminfo_too_small() {
        assert!(parse_streaminfo(&[0; 10]).is_err());
    }

    #[test]
    fn parse_streaminfo_bad_magic() {
        let mut h = vec![0u8; 42];
        h[0..4].copy_from_slice(b"NOPE");
        assert!(parse_streaminfo(&h).is_err());
    }

    #[test]
    fn parse_streaminfo_rejects_non_streaminfo_first_block() {
        let mut h = flac_header_44100_16_2();
        h[4] = 0x81; // last-block flag + block type 1 (padding), not STREAMINFO.
        let err = parse_streaminfo(&h).unwrap_err();
        assert!(err.to_string().contains("not STREAMINFO"));
    }

    #[test]
    fn parse_streaminfo_rejects_wrong_streaminfo_length() {
        let mut h = flac_header_44100_16_2();
        h[5..8].copy_from_slice(&[0x00, 0x00, 0x21]); // length 33
        let err = parse_streaminfo(&h).unwrap_err();
        assert!(err.to_string().contains("STREAMINFO length"));
    }

    #[test]
    fn parse_streaminfo_rejects_zero_sample_rate() {
        let mut h = flac_header_44100_16_2();
        h[18] = 0; // byte10 in STREAMINFO (offset 8+10)
        h[19] = 0; // byte11 in STREAMINFO
        h[20] &= 0x0F; // clear high nibble contributing remaining sample rate bits
        let err = parse_streaminfo(&h).unwrap_err();
        assert!(err.to_string().contains("sample rate must be nonzero"));
    }

    #[test]
    fn parse_streaminfo_rejects_invalid_bits_per_sample() {
        let mut h = flac_header_44100_16_2();
        // Encode bps-1 = 0 (=> 1 bit/sample, invalid in FLAC STREAMINFO).
        h[20] &= 0xFE;
        h[21] &= 0x0F;
        let err = parse_streaminfo(&h).unwrap_err();
        assert!(
            err.to_string()
                .contains("bits per sample must be in 4..=32")
        );
    }

    #[test]
    fn create_decoder_from_header() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_44100_16_2(),
        };
        let dec = create(&header).unwrap();
        assert_eq!(dec.sample_format.rate(), 44100);
        assert_eq!(dec.sample_format.bits(), 32);
        assert_eq!(dec.sample_format.channels(), 2);
    }

    #[test]
    fn output_encoding_is_float32() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_44100_16_2(),
        };
        let dec = create(&header).unwrap();
        assert_eq!(dec.output_encoding(), SampleEncoding::Float32);
    }

    #[test]
    fn decode_empty_input_returns_false() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_44100_16_2(),
        };
        let mut dec = create(&header).unwrap();
        let mut data = Vec::new();
        assert!(!dec.decode(&mut data).unwrap());
    }

    #[test]
    fn decode_invalid_frame_returns_false() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_44100_16_2(),
        };
        let mut dec = create(&header).unwrap();
        let mut data = vec![0u8; 8];
        let original = data.clone();
        assert!(!dec.decode(&mut data).unwrap());
        assert_eq!(data, original);
    }

    #[test]
    fn pcm_to_f32_into_overwrites_existing_output_and_uses_exact_length() {
        let pcm = [0i16.to_le_bytes(), i16::MAX.to_le_bytes()].concat();
        let mut out = vec![0xAA; 64];
        pcm_to_f32_into(&pcm, 16, &mut out).unwrap();
        assert_eq!(out.len(), 8);
        let f = bytes_to_f32(&out);
        assert_eq!(f.len(), 2);
        assert!((f[0] - 0.0).abs() < 1e-6);
        assert!((f[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn pcm_to_f32_into_ignores_trailing_partial_sample_bytes() {
        let mut pcm = [0i16.to_le_bytes(), i16::MAX.to_le_bytes()].concat();
        pcm.push(0x7F);
        let mut out = Vec::new();
        pcm_to_f32_into(&pcm, 16, &mut out).unwrap();
        assert_eq!(out.len(), 8);
        let f = bytes_to_f32(&out);
        assert_eq!(f.len(), 2);
        assert!((f[0] - 0.0).abs() < 1e-6);
        assert!((f[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn decode_32bit_interleaved_frame_to_f32() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_48000_32_2(),
        };
        let mut dec = create(&header).unwrap();
        let input = [
            0,
            i32::MAX,
            i32::MIN + 1,
            123_456_789,
            -987_654_321,
            77_777_777,
            -444_444_444,
            333_333_333,
        ];
        let mut data = encode_flac_frames(48_000, 2, 32, &input);
        assert!(dec.decode(&mut data).unwrap());
        let output = bytes_to_f32(&data);
        assert_eq!(output.len(), input.len());
        assert!((output[0] - 0.0).abs() < 1e-6);
        assert!((output[1] - 1.0).abs() < 1e-6);
        assert!(output[2] <= -1.0 + 1e-6);
        assert!((output[3] - (input[3] as f32 / i32::MAX as f32)).abs() < 1e-6);
    }

    #[test]
    fn decode_multiple_concatenated_frames_in_one_chunk() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_48000_32_2(),
        };
        let mut dec = create(&header).unwrap();

        let a = [0, i32::MAX, -123, 123, 456, -456, 789, -789];
        let b = [-1, 1, -2, 2, -3, 3, -4, 4];

        let mut all = encode_flac_frames(48_000, 2, 32, &a);
        all.extend_from_slice(&encode_flac_frames(48_000, 2, 32, &b));
        assert!(dec.decode(&mut all).unwrap());

        let output = bytes_to_f32(&all);
        assert_eq!(output.len(), a.len() + b.len());
        assert!((output[0] - 0.0).abs() < 1e-6);
        assert!((output[a.len()] - (-1_f32 / i32::MAX as f32)).abs() < 1e-6);
    }

    #[test]
    fn set_header_reinitializes_decoder_format() {
        let header1 = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_44100_16_2(),
        };
        let mut dec = create(&header1).unwrap();

        let mut payload2 = Vec::new();
        payload2.extend_from_slice(b"fLaC");
        payload2.push(0x80);
        payload2.extend_from_slice(&[0x00, 0x00, 0x22]);
        payload2.extend_from_slice(&[0x10, 0x00]);
        payload2.extend_from_slice(&[0x10, 0x00]);
        payload2.extend_from_slice(&[0; 6]);
        payload2.push(0x0B);
        payload2.push(0xB8);
        payload2.push(0x03);
        payload2.push(0x70);
        payload2.extend_from_slice(&[0; 20]);
        let header2 = CodecHeader {
            codec: "flac".into(),
            payload: payload2,
        };

        let sf = dec.set_header(&header2).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 32);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn decode_rusty_flac_streaming_frames() {
        let mut enc = RustyFlacEncoder::new(48_000, 2, 16).unwrap();
        enc.set_block_size(1152).unwrap();

        let header = CodecHeader {
            codec: "flac".into(),
            payload: enc.stream_info_placeholder().stream_header(),
        };
        let mut dec = create(&header).unwrap();

        let samples: Vec<i32> = (0..960).map(|i| (i as i32 * 67) - 32_000).collect();
        let mut decoded_samples = 0usize;

        for _ in 0..20 {
            enc.push_interleaved(&samples).unwrap();
            let mut chunk = Vec::new();
            for frame in enc.take_frames() {
                chunk.extend_from_slice(&frame.data);
            }
            if chunk.is_empty() {
                continue;
            }
            let decoded = dec.decode(&mut chunk).unwrap();
            assert!(decoded, "expected decoder to accept rusty_flac chunk");
            decoded_samples += chunk.len() / 4;
        }

        assert!(
            decoded_samples > 0,
            "expected decoded audio from rusty_flac frames"
        );
    }

    #[test]
    fn decode_prefixed_stream_does_not_use_header_scratch() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_48000_32_2(),
        };
        let mut dec = create(&header).unwrap();
        let input = [123_i32, -456, 789, -1011];
        let mut data = header.payload.clone();
        data.extend_from_slice(&encode_flac_frames(48_000, 2, 32, &input));

        assert!(dec.decode(&mut data).unwrap());
        assert_eq!(dec.decode_input_scratch.len(), 0);
    }

    #[test]
    fn decode_nonprefixed_micro_loop_reuses_scratch_capacities() {
        let header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_48000_32_2(),
        };
        let mut dec = create(&header).unwrap();

        let input = [0_i32, i32::MAX, i32::MIN + 1, 123_456_789];
        let payload = encode_flac_frames(48_000, 2, 32, &input);
        let mut data = payload.clone();

        let mut prefixed_cap = 0usize;
        let mut pcm_cap = 0usize;
        let mut out_cap = 0usize;
        for _ in 0..200 {
            data.clear();
            data.extend_from_slice(&payload);
            assert!(dec.decode(&mut data).unwrap());
            assert_eq!(data.len(), input.len() * 4);

            if prefixed_cap == 0 {
                prefixed_cap = dec.decode_input_scratch.capacity();
                pcm_cap = dec.pcm_scratch.capacity();
                out_cap = data.capacity();
                assert!(prefixed_cap >= header.payload.len() + payload.len());
                assert!(pcm_cap > 0);
                assert!(out_cap >= data.len());
            } else {
                assert_eq!(
                    dec.decode_input_scratch.capacity(),
                    prefixed_cap,
                    "prefixed input scratch capacity should remain stable"
                );
                assert_eq!(
                    dec.pcm_scratch.capacity(),
                    pcm_cap,
                    "decoded PCM scratch capacity should remain stable"
                );
                assert_eq!(
                    data.capacity(),
                    out_cap,
                    "output buffer capacity should remain stable"
                );
            }
        }
    }

    #[test]
    fn set_header_error_preserves_previous_decoder_state() {
        let valid_header = CodecHeader {
            codec: "flac".into(),
            payload: flac_header_48000_32_2(),
        };
        let mut dec = create(&valid_header).unwrap();

        let input = [i32::MAX, i32::MIN + 1, 123_456, -123_456];
        let mut before = encode_flac_frames(48_000, 2, 32, &input);
        assert!(dec.decode(&mut before).unwrap());
        let before_out = bytes_to_f32(&before);
        assert_eq!(before_out.len(), input.len());
        assert!((before_out[0] - 1.0).abs() < 1e-6);

        let mut bad = flac_header_44100_16_2();
        bad[0..4].copy_from_slice(b"NOPE");
        let err = dec
            .set_header(&CodecHeader {
                codec: "flac".into(),
                payload: bad,
            })
            .unwrap_err();
        assert!(err.to_string().contains("not a FLAC header"));
        assert_eq!(dec.sample_format.rate(), 48000);
        assert_eq!(dec.sample_format.bits(), 32);
        assert_eq!(dec.sample_format.channels(), 2);

        let mut after = encode_flac_frames(48_000, 2, 32, &input);
        assert!(dec.decode(&mut after).unwrap());
        let after_out = bytes_to_f32(&after);
        assert_eq!(after_out.len(), input.len());
        assert!((after_out[0] - 1.0).abs() < 1e-6);
    }
}

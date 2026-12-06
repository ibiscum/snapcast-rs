//! FLAC decoder using flac-codec.
//!
//! The snapserver sends a FLAC stream header (fLaC + STREAMINFO) as the CodecHeader,
//! then one or more concatenated raw FLAC frames as WireChunk payloads.

use anyhow::{Result, bail};
use flac_codec::decode::FlacStreamReader;
use std::io::{BufReader, Cursor, ErrorKind};
use snapcast_proto::SampleFormat;
use snapcast_proto::message::codec_header::CodecHeader;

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

    Ok(SampleFormat::new(
        sample_rate,
        bits_per_sample as u16,
        channels as u16,
    ))
}

fn sample_i32_to_f32(sample: i32, bits_per_sample: u32) -> Result<f32> {
    if bits_per_sample == 0 || bits_per_sample > 32 {
        bail!("invalid bits_per_sample in FLAC frame: {bits_per_sample}");
    }

    if bits_per_sample == 32 {
        return Ok(sample as f32 / i32::MAX as f32);
    }

    let denom = ((1_i64 << (bits_per_sample - 1)) - 1) as f32;
    Ok(sample as f32 / denom)
}

/// FLAC audio decoder using flac-codec.
pub struct FlacDecoder {
    sample_format: SampleFormat,
    source_rate: u32,
    source_channels: u8,
    source_bits: u32,
    frame_id: u64,
}

impl FlacDecoder {
    fn new_from_streaminfo(sf: SampleFormat) -> Self {
        // Report 32-bit because we output f32 samples regardless of source bit depth.
        let output_format = SampleFormat::new(sf.rate(), 32, sf.channels());
        Self {
            sample_format: output_format,
            source_rate: sf.rate(),
            source_channels: sf.channels() as u8,
            source_bits: sf.bits().into(),
            frame_id: 0,
        }
    }
}

impl Decoder for FlacDecoder {
    fn set_header(&mut self, header: &CodecHeader) -> Result<SampleFormat> {
        tracing::trace!(
            codec = "flac",
            payload_len = header.payload.len(),
            "set_header"
        );
        let sf = parse_streaminfo(&header.payload)?;
        *self = Self::new_from_streaminfo(sf);
        Ok(self.sample_format)
    }

    fn decode(&mut self, data: &mut Vec<u8>) -> Result<bool> {
        if data.is_empty() {
            return Ok(false);
        }

        tracing::trace!(
            codec = "flac",
            input_bytes = data.len(),
            frame_id = self.frame_id,
            "decode"
        );

        let cursor = Cursor::new(data.as_slice());
        let mut reader = FlacStreamReader::new(BufReader::new(cursor));
        let mut out_samples = Vec::new();
        let mut decoded_any = false;

        loop {
            match reader.read() {
                Ok(frame) => {
                    if frame.sample_rate != self.source_rate
                        || frame.channels != self.source_channels
                        || frame.bits_per_sample != self.source_bits
                    {
                        tracing::warn!(
                            codec = "flac",
                            frame_id = self.frame_id,
                            frame_rate = frame.sample_rate,
                            frame_channels = frame.channels,
                            frame_bits = frame.bits_per_sample,
                            expected_rate = self.source_rate,
                            expected_channels = self.source_channels,
                            expected_bits = self.source_bits,
                            "decoded frame parameters differ from STREAMINFO; dropping frame"
                        );
                        continue;
                    }

                    for &sample in frame.samples {
                        out_samples.push(sample_i32_to_f32(sample, frame.bits_per_sample)?);
                    }
                    self.frame_id += 1;
                    decoded_any = true;
                }
                Err(flac_codec::Error::Io(err)) if err.kind() == ErrorKind::UnexpectedEof => break,
                Err(e) => {
                    tracing::warn!(
                        codec = "flac",
                        frame_id = self.frame_id,
                        error = %e,
                        "decode failed for FLAC chunk"
                    );
                    break;
                }
            }
        }

        if !decoded_any {
            return Ok(false);
        }

        let mut out = Vec::with_capacity(out_samples.len() * 4);
        for sample in out_samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        *data = out;
        Ok(true)
    }

    fn output_encoding(&self) -> SampleEncoding {
        SampleEncoding::Float32
    }
}

/// Create a FlacDecoder from a CodecHeader (convenience for factory use).
pub fn create(header: &CodecHeader) -> Result<FlacDecoder> {
    let sf = parse_streaminfo(&header.payload)?;
    Ok(FlacDecoder::new_from_streaminfo(sf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flac_codec::encode::{FlacStreamWriter, Options};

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
}

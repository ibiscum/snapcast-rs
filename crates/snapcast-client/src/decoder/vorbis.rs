//! Vorbis decoder using symphonia.
//!
//! The snapserver sends Ogg/Vorbis stream headers as the CodecHeader,
//! then Ogg pages containing Vorbis audio data as WireChunk payloads.

use anyhow::{Result, bail};
use snapcast_proto::SampleFormat;
use snapcast_proto::message::codec_header::CodecHeader;
use symphonia::core::audio::Channels;
use symphonia::core::codecs::audio::well_known::CODEC_ID_VORBIS;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoderOptions};
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration, Timestamp};

use crate::decoder::Decoder;
use crate::stream::SampleEncoding;

/// Parse the Vorbis identification header from an Ogg bitstream.
///
/// The CodecHeader payload is a complete Ogg bitstream containing the 3 Vorbis
/// header packets. We parse the first Ogg page to find the Vorbis identification
/// header and extract sample rate and channels.
///
/// Decoder output is f32 (32-bit) to preserve Vorbis sample precision.
fn parse_vorbis_header(payload: &[u8]) -> Result<SampleFormat> {
    // Find OggS capture pattern
    if payload.len() < 28 || &payload[0..4] != b"OggS" {
        bail!("not an Ogg bitstream");
    }
    if payload[4] != 0 {
        bail!("unsupported Ogg bitstream version {}", payload[4]);
    }

    // Ogg page header: 27 bytes fixed + segment table
    let num_segments = payload[26] as usize;
    let header_size = 27 + num_segments;
    if payload.len() < header_size {
        bail!("Ogg page header truncated");
    }
    let segments = &payload[27..header_size];
    let page_data_len: usize = segments.iter().map(|&v| v as usize).sum();
    if payload.len() < header_size + page_data_len {
        bail!("Ogg page data truncated");
    }

    let mut first_packet_len = 0usize;
    let mut packet_complete = false;
    for &segment_len in segments {
        first_packet_len += segment_len as usize;
        if segment_len < 255 {
            packet_complete = true;
            break;
        }
    }
    if !packet_complete {
        bail!("Vorbis identification packet is incomplete in first Ogg page");
    }

    // Vorbis identification header: type(1) + "vorbis"(6) + version(4) + channels(1) + rate(4)
    if first_packet_len < 16 {
        bail!("Vorbis identification header too small");
    }
    let packet_start = header_size;
    let packet_end = packet_start + first_packet_len;
    let first_packet = &payload[packet_start..packet_end];
    if first_packet[0] != 1 || &first_packet[1..7] != b"vorbis" {
        bail!("not a Vorbis identification header");
    }

    let version = u32::from_le_bytes(first_packet[7..11].try_into().unwrap());
    if version != 0 {
        bail!("unsupported Vorbis version {version}");
    }

    let channels = first_packet[11] as u16;
    let sample_rate = u32::from_le_bytes(first_packet[12..16].try_into().unwrap());

    if sample_rate == 0 || channels == 0 {
        bail!("invalid Vorbis header: rate={sample_rate}, channels={channels}");
    }

    // Vorbis is float internally; output as f32 to preserve full precision.
    let sf = SampleFormat::new(sample_rate, 32, channels);

    Ok(sf)
}

/// Vorbis audio decoder using symphonia.
pub struct VorbisDecoder {
    decoder: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
    sample_format: SampleFormat,
    packet_id: u64,
    sample_scratch: Vec<f32>,
}

impl VorbisDecoder {
    fn from_header(header: &CodecHeader) -> Result<Self> {
        let sf = parse_vorbis_header(&header.payload)?;
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_VORBIS)
            .with_sample_rate(sf.rate())
            .with_channels(Channels::Discrete(sf.channels()))
            .with_extra_data(header.payload.clone().into_boxed_slice());
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow::anyhow!("failed to create Vorbis decoder: {e}"))?;
        Ok(Self {
            decoder,
            sample_format: sf,
            packet_id: 0,
            sample_scratch: Vec::new(),
        })
    }
}

impl Decoder for VorbisDecoder {
    fn set_header(&mut self, header: &CodecHeader) -> Result<SampleFormat> {
        *self = Self::from_header(header)?;
        Ok(self.sample_format)
    }

    fn decode(&mut self, data: &mut Vec<u8>) -> Result<bool> {
        if data.is_empty() {
            return Ok(false);
        }

        tracing::trace!(
            codec = "vorbis",
            input_bytes = data.len(),
            packet_id = self.packet_id,
            "decode"
        );

        let packet = Packet::new(
            0,
            Timestamp::new(self.packet_id as i64),
            Duration::ZERO,
            data.as_slice(),
        );
        self.packet_id += 1;

        let decoded = match self.decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(e) => {
                tracing::warn!(codec = "vorbis", error = %e, "decode failed");
                return Ok(false);
            }
        };

        let sample_count = decoded.samples_interleaved();
        self.sample_scratch.resize(sample_count, 0.0);
        decoded.copy_to_slice_interleaved(&mut self.sample_scratch);

        data.resize(sample_count * 4, 0);
        for (sample, out_chunk) in self
            .sample_scratch
            .iter()
            .zip(data.chunks_exact_mut(4))
        {
            out_chunk.copy_from_slice(&sample.to_le_bytes());
        }
        Ok(true)
    }

    fn output_encoding(&self) -> SampleEncoding {
        SampleEncoding::Float32
    }
}

/// Create a VorbisDecoder from a CodecHeader.
pub fn create(header: &CodecHeader) -> Result<VorbisDecoder> {
    VorbisDecoder::from_header(header)
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::audio::{AudioBuffer, AudioMut, AudioSpec, Channels, GenericAudioBufferRef};
    use symphonia::core::codecs::audio::FinalizeResult;
    use symphonia::core::codecs::{CodecInfo, audio::AudioCodecParameters, audio::AudioDecoder};
    use symphonia::core::errors::{Error as SymphoniaError, Result as SymphoniaResult};
    use symphonia::core::packet::PacketRef;

    struct AlwaysErrDecoder {
        params: AudioCodecParameters,
        last: AudioBuffer<f32>,
    }

    impl AlwaysErrDecoder {
        fn new() -> Self {
            Self {
                params: AudioCodecParameters::new(),
                last: AudioBuffer::new(AudioSpec::new(48_000, Channels::Discrete(2)), 0),
            }
        }
    }

    impl AudioDecoder for AlwaysErrDecoder {
        fn reset(&mut self) {}

        fn codec_info(&self) -> &CodecInfo {
            static CODEC_INFO: CodecInfo = CodecInfo {
                short_name: "test",
                long_name: "test",
                profiles: &[],
            };
            &CODEC_INFO
        }

        fn codec_params(&self) -> &AudioCodecParameters {
            &self.params
        }

        fn decode_ref(
            &mut self,
            _packet: &PacketRef<'_>,
        ) -> SymphoniaResult<GenericAudioBufferRef<'_>> {
            Err(SymphoniaError::DecodeError("forced decoder failure"))
        }

        fn finalize(&mut self) -> FinalizeResult {
            FinalizeResult::default()
        }

        fn last_decoded(&self) -> GenericAudioBufferRef<'_> {
            GenericAudioBufferRef::F32(&self.last)
        }
    }

    struct FixedF32Decoder {
        params: AudioCodecParameters,
        last: AudioBuffer<f32>,
    }

    impl FixedF32Decoder {
        fn new() -> Self {
            let mut last = AudioBuffer::new(AudioSpec::new(48_000, Channels::Discrete(2)), 2);
            last.resize_with_silence(2);
            last.copy_from_slice_interleaved(&[0.25_f32, -0.5_f32, 0.75_f32, -1.0_f32]);
            Self {
                params: AudioCodecParameters::new(),
                last,
            }
        }
    }

    impl AudioDecoder for FixedF32Decoder {
        fn reset(&mut self) {}

        fn codec_info(&self) -> &CodecInfo {
            static CODEC_INFO: CodecInfo = CodecInfo {
                short_name: "test",
                long_name: "test",
                profiles: &[],
            };
            &CODEC_INFO
        }

        fn codec_params(&self) -> &AudioCodecParameters {
            &self.params
        }

        fn decode_ref(
            &mut self,
            _packet: &PacketRef<'_>,
        ) -> SymphoniaResult<GenericAudioBufferRef<'_>> {
            Ok(GenericAudioBufferRef::F32(&self.last))
        }

        fn finalize(&mut self) -> FinalizeResult {
            FinalizeResult::default()
        }

        fn last_decoded(&self) -> GenericAudioBufferRef<'_> {
            GenericAudioBufferRef::F32(&self.last)
        }
    }

    fn make_test_decoder() -> VorbisDecoder {
        VorbisDecoder {
            decoder: Box::new(AlwaysErrDecoder::new()),
            sample_format: SampleFormat::new(44_100, 32, 2),
            packet_id: 0,
            sample_scratch: Vec::new(),
        }
    }

    /// Build a minimal Ogg page containing a Vorbis identification header.
    /// 44100 Hz, 2 channels.
    fn ogg_vorbis_header_44100_2() -> Vec<u8> {
        let mut page = Vec::new();

        // -- Vorbis identification header packet --
        let mut vorbis_id = Vec::new();
        vorbis_id.push(1u8); // packet type = identification
        vorbis_id.extend_from_slice(b"vorbis");
        vorbis_id.extend_from_slice(&0u32.to_le_bytes()); // version
        vorbis_id.push(2); // channels
        vorbis_id.extend_from_slice(&44100u32.to_le_bytes()); // sample rate
        vorbis_id.extend_from_slice(&0i32.to_le_bytes()); // bitrate max
        vorbis_id.extend_from_slice(&128000i32.to_le_bytes()); // bitrate nominal
        vorbis_id.extend_from_slice(&0i32.to_le_bytes()); // bitrate min
        vorbis_id.push(0xb8); // blocksize 0=256, 1=2048 → (8<<4)|11 = 0xb8
        vorbis_id.push(1); // framing bit

        let packet_len = vorbis_id.len();

        // -- Ogg page header --
        page.extend_from_slice(b"OggS"); // capture pattern
        page.push(0); // version
        page.push(0x02); // header type: beginning of stream
        page.extend_from_slice(&0u64.to_le_bytes()); // granule position
        page.extend_from_slice(&1u32.to_le_bytes()); // serial number
        page.extend_from_slice(&0u32.to_le_bytes()); // page sequence
        page.extend_from_slice(&0u32.to_le_bytes()); // CRC (skip for test)
        page.push(1); // 1 segment
        page.push(packet_len as u8); // segment size

        // -- Packet data --
        page.extend_from_slice(&vorbis_id);

        page
    }

    #[test]
    fn parse_header_44100_2() {
        let payload = ogg_vorbis_header_44100_2();
        let sf = parse_vorbis_header(&payload).unwrap();
        assert_eq!(sf.rate(), 44100);
        assert_eq!(sf.channels(), 2);
        assert_eq!(sf.bits(), 32);
    }

    #[test]
    fn parse_header_48000_6() {
        let mut page = Vec::new();
        let mut vorbis_id = Vec::new();
        vorbis_id.push(1u8);
        vorbis_id.extend_from_slice(b"vorbis");
        vorbis_id.extend_from_slice(&0u32.to_le_bytes());
        vorbis_id.push(6); // 6 channels
        vorbis_id.extend_from_slice(&48000u32.to_le_bytes());
        // pad to 16 bytes minimum
        vorbis_id.resize(30, 0);

        let packet_len = vorbis_id.len();
        page.extend_from_slice(b"OggS");
        page.push(0);
        page.push(0x02);
        page.extend_from_slice(&0u64.to_le_bytes());
        page.extend_from_slice(&1u32.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes());
        page.push(1);
        page.push(packet_len as u8);
        page.extend_from_slice(&vorbis_id);

        let sf = parse_vorbis_header(&page).unwrap();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.channels(), 6);
    }

    #[test]
    fn not_ogg_fails() {
        assert!(parse_vorbis_header(b"NOPE_not_ogg_data_at_all!!!!!").is_err());
    }

    #[test]
    fn not_vorbis_fails() {
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0);
        page.push(0);
        page.extend_from_slice(&[0; 20]); // rest of ogg header
        page.push(1); // 1 segment
        page.push(16); // segment size
        page.extend_from_slice(&[0; 16]); // not a vorbis packet
        assert!(parse_vorbis_header(&page).is_err());
    }

    #[test]
    fn ogg_page_header_truncated_fails() {
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.resize(27, 0);
        page[26] = 4; // claims 4 lacing bytes, but none follow
        assert!(parse_vorbis_header(&page).is_err());
    }

    #[test]
    fn invalid_vorbis_header_zero_channels_fails() {
        let mut page = ogg_vorbis_header_44100_2();
        // Identification header channel byte offset in this helper layout.
        let channels_offset = 28 + 1 + 6 + 4;
        page[channels_offset] = 0;
        assert!(parse_vorbis_header(&page).is_err());
    }

    #[test]
    fn invalid_vorbis_header_nonzero_version_fails() {
        let mut page = ogg_vorbis_header_44100_2();
        // Identification header version bytes in this helper layout.
        let version_offset = 28 + 1 + 6;
        page[version_offset..version_offset + 4].copy_from_slice(&1u32.to_le_bytes());
        let err = parse_vorbis_header(&page).unwrap_err();
        assert!(err.to_string().contains("unsupported Vorbis version"));
    }

    #[test]
    fn invalid_vorbis_header_zero_rate_fails() {
        let mut page = ogg_vorbis_header_44100_2();
        // Identification header sample-rate bytes in this helper layout.
        let sample_rate_offset = 28 + 1 + 6 + 4 + 1;
        page[sample_rate_offset..sample_rate_offset + 4].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_vorbis_header(&page).is_err());
    }

    #[test]
    fn ogg_page_data_truncated_fails() {
        let mut page = ogg_vorbis_header_44100_2();
        page.pop();
        assert!(parse_vorbis_header(&page).is_err());
    }

    #[test]
    fn first_packet_short_even_if_next_packet_has_data_fails() {
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0);
        page.push(0x02);
        page.extend_from_slice(&0u64.to_le_bytes());
        page.extend_from_slice(&1u32.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes());
        page.push(2); // two lacing segments
        page.push(8); // first packet is too short
        page.push(16); // second packet bytes
        page.extend_from_slice(&[1, b'v', b'o', b'r', b'b', b'i', b's', 0]); // 8-byte packet
        page.extend_from_slice(&[0u8; 16]); // second packet data
        assert!(parse_vorbis_header(&page).is_err());
    }

    #[test]
    fn output_encoding_is_float32() {
        let dec = make_test_decoder();
        assert_eq!(dec.output_encoding(), SampleEncoding::Float32);
    }

    #[test]
    fn decode_empty_input_returns_false() {
        let mut dec = make_test_decoder();
        let mut data = Vec::new();
        assert!(!dec.decode(&mut data).unwrap());
    }

    #[test]
    fn decode_invalid_frame_returns_false() {
        let mut dec = make_test_decoder();
        let mut data = vec![0xFF, 0x00, 0xAA, 0x55];
        let original = data.clone();
        assert!(!dec.decode(&mut data).unwrap());
        assert_eq!(data, original);
    }

    #[test]
    fn set_header_error_keeps_existing_state() {
        let mut dec = make_test_decoder();
        let header = CodecHeader {
            codec: "vorbis".into(),
            payload: b"not an ogg stream".to_vec(),
        };
        assert!(dec.set_header(&header).is_err());
        assert_eq!(dec.sample_format.rate(), 44_100);
        assert_eq!(dec.sample_format.bits(), 32);
        assert_eq!(dec.sample_format.channels(), 2);
    }

    #[test]
    fn decode_success_reuses_output_and_sample_scratch_capacity() {
        let mut dec = VorbisDecoder {
            decoder: Box::new(FixedF32Decoder::new()),
            sample_format: SampleFormat::new(48_000, 32, 2),
            packet_id: 0,
            sample_scratch: Vec::new(),
        };
        let mut data = vec![1, 2, 3];
        assert!(dec.decode(&mut data).unwrap());
        assert_eq!(data.len(), 16);
        assert_eq!(f32::from_le_bytes(data[0..4].try_into().unwrap()), 0.25_f32);
        assert_eq!(f32::from_le_bytes(data[4..8].try_into().unwrap()), -0.5_f32);
        let out_capacity = data.capacity();
        let scratch_capacity = dec.sample_scratch.capacity();
        assert!(scratch_capacity >= 4);

        data.clear();
        data.extend_from_slice(&[9, 8, 7, 6, 5]);
        assert!(dec.decode(&mut data).unwrap());
        assert_eq!(data.len(), 16);
        assert_eq!(data.capacity(), out_capacity);
        assert_eq!(dec.sample_scratch.capacity(), scratch_capacity);
    }
}

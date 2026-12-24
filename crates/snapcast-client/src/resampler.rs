//! Sample rate conversion using rubato.
//!
//! Activated when the server sample rate differs from the player sample rate.

use anyhow::{Result, ensure};
use audioadapter_buffers::direct::InterleavedSlice;
use rtrb::{Consumer, Producer, RingBuffer};
#[cfg(feature = "adaptive-resampling")]
use rubato::{
    Adjustable, Async, FixedAsync, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use rubato::{Fft, FixedSync, Resampler as RubatoResampler};
use snapcast_proto::SampleFormat;

use crate::stream::SampleEncoding;

/// Resampler that converts between sample rates.
pub struct Resampler {
    resampler: Fft<f64>,
    in_format: SampleFormat,
    in_encoding: SampleEncoding,
    out_format: SampleFormat,
    channels: usize,
    input_scratch: Vec<f64>,
    output_scratch: Vec<f64>,
}

#[derive(Clone, Copy)]
enum DecodeMode {
    I16,
    I24InLe32,
    I32,
    F32,
}

const I16_SCALE_F64: f64 = 1.0 / i16::MAX as f64;
const I24_IN_LE32_SCALE_F64: f64 = 1.0 / snapcast_proto::PCM_24BIT_MAX as f64;
const I32_SCALE_F64: f64 = 1.0 / i32::MAX as f64;

/// Adaptive output-driven resampler for device-clocked playback loops.
///
/// Uses rubato's asynchronous sinc resampler in `FixedAsync::Output` mode so
/// output block size stays constant while required input frames can vary.
#[cfg(feature = "adaptive-resampling")]
pub struct AdaptiveResampler {
    resampler: Async<f64>,
    in_format: SampleFormat,
    in_encoding: SampleEncoding,
    channels: usize,
    input_scratch: Vec<f64>,
    output_scratch: Vec<f64>,
}

impl Resampler {
    /// Create a fixed-input resampler. Returns `None` if the target rate is zero
    /// or matches the input rate. Only the rate is used from `out_format`.
    pub fn new_if_needed(
        in_format: SampleFormat,
        out_format: SampleFormat,
        in_encoding: SampleEncoding,
        chunk_frames: usize,
    ) -> Result<Option<Self>> {
        if out_format.rate() == 0 || out_format.rate() == in_format.rate() {
            return Ok(None);
        }

        let channels = in_format.channels() as usize;
        ensure!(channels != 0, "cannot resample 0 channels");
        ensure!(
            chunk_frames >= 2,
            "resampling requires at least 2 frames per block"
        );
        ensure!(
            matches!(
                (in_encoding, in_format.bits()),
                (SampleEncoding::PcmInt, 16 | 24 | 32) | (SampleEncoding::Float32, 32)
            ),
            "unsupported resampler input: {:?} with {} bits",
            in_encoding,
            in_format.bits()
        );

        let resampler = Fft::new(
            in_format.rate() as usize,
            out_format.rate() as usize,
            chunk_frames,
            channels,
            FixedSync::Input,
        )?;
        let input_frames = resampler.input_frames_next();
        let output_frames = resampler.output_frames_next();

        Ok(Some(Self {
            resampler,
            in_format,
            in_encoding,
            out_format,
            channels,
            input_scratch: vec![0.0; input_frames * channels],
            output_scratch: vec![0.0; output_frames * channels],
        }))
    }

    /// Number of complete input frames required by each call to [`Self::process`].
    pub fn input_frames(&self) -> usize {
        self.resampler.input_frames_next()
    }

    /// Number of output frames currently produced per [`Self::process`] call.
    pub fn output_frames(&self) -> usize {
        self.resampler.output_frames_next()
    }

    /// Filter delay in output frames.
    pub fn output_delay(&self) -> usize {
        self.resampler.output_delay()
    }

    /// Resample one fixed-size block of interleaved samples in-place.
    ///
    /// Trailing partial-frame bytes are ignored. An incorrect number of
    /// complete frames returns an error without consuming any input.
    /// Output is interleaved little-endian f32 and may be empty while an FFT
    /// block accumulates. Scratch buffers are allocated once and reused.
    pub fn process(&mut self, data: &mut Vec<u8>) -> Result<()> {
        let sample_size = usize::from(self.in_format.sample_size());
        let mode = decode_mode(self.in_encoding, self.in_format.bits(), sample_size);
        let frame_size = self.channels * sample_size;
        let in_frames = data.len() / frame_size;
        let expected = self.input_frames();
        ensure!(
            in_frames == expected,
            "resampler needs {expected} input frames, got {in_frames}"
        );
        let in_samples = in_frames * self.channels;
        if self.input_scratch.len() != in_samples {
            self.input_scratch.resize(in_samples, 0.0);
        }
        decode_interleaved_samples(
            &data[..in_samples * sample_size],
            mode,
            &mut self.input_scratch[..in_samples],
        );

        let out_frames_cap = self.resampler.output_frames_next();
        let out_samples_cap = out_frames_cap * self.channels;
        if self.output_scratch.len() != out_samples_cap {
            self.output_scratch.resize(out_samples_cap, 0.0);
        }

        let in_adapter = InterleavedSlice::new(&self.input_scratch, self.channels, in_frames)?;
        let mut out_adapter =
            InterleavedSlice::new_mut(&mut self.output_scratch, self.channels, out_frames_cap)?;
        let (_, out_frames) =
            self.resampler
                .process_into_buffer(&in_adapter, &mut out_adapter, None)?;
        let out_samples = out_frames * self.channels;

        encode_f32_output(&self.output_scratch[..out_samples], data);

        Ok(())
    }

    /// Output encoding is always f32 (rubato works in f64 internally).
    pub fn output_encoding(&self) -> SampleEncoding {
        SampleEncoding::Float32
    }

    /// Output format: same channels as input, 32-bit, at the target rate.
    pub fn output_format(&self) -> SampleFormat {
        SampleFormat::new(self.out_format.rate(), 32, self.in_format.channels())
    }
}

#[cfg(feature = "adaptive-resampling")]
impl AdaptiveResampler {
    /// Create an output-driven adaptive resampler when rates differ.
    ///
    /// `output_frames` is the fixed output chunk size (for example ALSA period
    /// frames). Returns `None` when no resampling is needed.
    pub fn new_if_needed(
        in_format: SampleFormat,
        out_format: SampleFormat,
        in_encoding: SampleEncoding,
        output_frames: usize,
    ) -> Result<Option<Self>> {
        if out_format.rate() == 0 || out_format.rate() == in_format.rate() {
            return Ok(None);
        }

        let channels = in_format.channels() as usize;
        ensure!(channels != 0, "cannot resample 0 channels");
        ensure!(
            output_frames >= 2,
            "resampling requires at least 2 output frames"
        );
        ensure!(
            matches!(
                (in_encoding, in_format.bits()),
                (SampleEncoding::PcmInt, 16 | 24 | 32) | (SampleEncoding::Float32, 32)
            ),
            "unsupported resampler input: {:?} with {} bits",
            in_encoding,
            in_format.bits()
        );
        ensure!(
            in_format.channels() == out_format.channels(),
            "cannot resample {} input channels to {} output channels",
            in_format.channels(),
            out_format.channels()
        );

        let ratio = out_format.rate() as f64 / in_format.rate() as f64;
        let params = SincInterpolationParameters::new(128, WindowFunction::BlackmanHarris2)
            .oversampling_factor(128)
            .interpolation(SincInterpolationType::Cubic);
        let resampler = Async::new_sinc(
            ratio,
            1.0003,
            &params,
            output_frames,
            channels,
            FixedAsync::Output,
        )?;
        let input_frames = resampler.input_frames_next();
        let output_frames = resampler.output_frames_next();
        Ok(Some(Self {
            resampler,
            in_format,
            in_encoding,
            channels,
            input_scratch: vec![0.0; input_frames * channels],
            output_scratch: vec![0.0; output_frames * channels],
        }))
    }

    /// Number of complete input frames required by the next call.
    pub fn input_frames(&self) -> usize {
        self.resampler.input_frames_next()
    }

    /// Number of output frames produced per call.
    pub fn output_frames(&self) -> usize {
        self.resampler.output_frames_next()
    }

    /// Filter delay in output frames.
    pub fn output_delay(&self) -> usize {
        self.resampler.output_delay()
    }

    /// Adjust the resample ratio relative to the nominal ratio.
    pub fn set_ratio_relative(&mut self, ratio: f64, ramp: bool) -> Result<()> {
        self.resampler.set_resample_ratio_relative(ratio, ramp)?;
        Ok(())
    }

    /// Resample one input chunk into fixed-size interleaved f32 bytes.
    pub fn process(&mut self, data: &mut Vec<u8>) -> Result<()> {
        let sample_size = usize::from(self.in_format.sample_size());
        let mode = decode_mode(self.in_encoding, self.in_format.bits(), sample_size);
        let frame_size = self.channels * sample_size;
        let in_frames = data.len() / frame_size;
        let expected = self.input_frames();
        ensure!(
            in_frames == expected,
            "resampler needs {expected} input frames, got {in_frames}"
        );

        let in_samples = in_frames * self.channels;
        if self.input_scratch.len() != in_samples {
            self.input_scratch.resize(in_samples, 0.0);
        }
        decode_interleaved_samples(
            &data[..in_samples * sample_size],
            mode,
            &mut self.input_scratch[..in_samples],
        );

        let out_frames_cap = self.output_frames();
        let out_samples_cap = out_frames_cap * self.channels;
        if self.output_scratch.len() != out_samples_cap {
            self.output_scratch.resize(out_samples_cap, 0.0);
        }

        let in_adapter = InterleavedSlice::new(&self.input_scratch, self.channels, in_frames)?;
        let mut out_adapter =
            InterleavedSlice::new_mut(&mut self.output_scratch, self.channels, out_frames_cap)?;
        let (_, out_frames) =
            self.resampler
                .process_into_buffer(&in_adapter, &mut out_adapter, None)?;

        let out_samples = out_frames * self.channels;
        encode_f32_output(&self.output_scratch[..out_samples], data);
        Ok(())
    }
}

/// Lock-free SPSC buffering bridge between variable-sized producers/consumers
/// and fixed-size resampler blocks.
pub struct SpscResamplerBridge {
    inner: Resampler,
    input_producer: Producer<u8>,
    input_consumer: Consumer<u8>,
    output_producer: Producer<u8>,
    output_consumer: Consumer<u8>,
    process_block: Vec<u8>,
    pop_block: Vec<u8>,
    input_block_bytes: usize,
    output_block_bytes_cap: usize,
}

#[inline]
fn decode_mode(in_encoding: SampleEncoding, bits: u16, sample_size: usize) -> DecodeMode {
    match (in_encoding, bits, sample_size) {
        (SampleEncoding::PcmInt, 16, 2) => DecodeMode::I16,
        (SampleEncoding::PcmInt, 24, 4) => DecodeMode::I24InLe32,
        (SampleEncoding::PcmInt, 32, 4) => DecodeMode::I32,
        (SampleEncoding::Float32, 32, 4) => DecodeMode::F32,
        _ => unreachable!("input format validated at construction"),
    }
}

#[inline]
fn decode_interleaved_samples(input: &[u8], mode: DecodeMode, out: &mut [f64]) {
    match mode {
        DecodeMode::I16 => {
            for (dst, sample_bytes) in out.iter_mut().zip(input.chunks_exact(2)) {
                *dst =
                    i16::from_le_bytes([sample_bytes[0], sample_bytes[1]]) as f64 * I16_SCALE_F64;
            }
        }
        DecodeMode::I24InLe32 => {
            for (dst, sample_bytes) in out.iter_mut().zip(input.chunks_exact(4)) {
                let sign = if (sample_bytes[2] & 0x80) != 0 {
                    0xFF
                } else {
                    0x00
                };
                *dst = i32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sign])
                    as f64
                    * I24_IN_LE32_SCALE_F64;
            }
        }
        DecodeMode::I32 => {
            for (dst, sample_bytes) in out.iter_mut().zip(input.chunks_exact(4)) {
                *dst = i32::from_le_bytes([
                    sample_bytes[0],
                    sample_bytes[1],
                    sample_bytes[2],
                    sample_bytes[3],
                ]) as f64
                    * I32_SCALE_F64;
            }
        }
        DecodeMode::F32 => {
            for (dst, sample_bytes) in out.iter_mut().zip(input.chunks_exact(4)) {
                *dst = f32::from_le_bytes([
                    sample_bytes[0],
                    sample_bytes[1],
                    sample_bytes[2],
                    sample_bytes[3],
                ]) as f64;
            }
        }
    }
}

#[inline]
fn encode_f32_output(samples: &[f64], out: &mut Vec<u8>) {
    out.resize(samples.len() * 4, 0);
    for (src, dst) in samples.iter().zip(out.chunks_exact_mut(4)) {
        dst.copy_from_slice(&(*src as f32).to_le_bytes());
    }
}

impl SpscResamplerBridge {
    /// Create a lock-free bridge around a fixed-block resampler.
    ///
    /// `input_capacity_frames` and `output_capacity_frames` define the queue
    /// capacities (in frames) on the producer and consumer sides.
    pub fn new(
        inner: Resampler,
        input_capacity_frames: usize,
        output_capacity_frames: usize,
    ) -> Result<Self> {
        let input_frame_size = usize::from(inner.in_format.frame_size());
        let output_frame_size = usize::from(inner.output_format().frame_size());
        let input_block_bytes = inner.input_frames() * input_frame_size;
        let output_block_bytes_cap = inner.output_frames() * output_frame_size;

        ensure!(
            input_capacity_frames > 0,
            "input ring capacity must be > 0 frames"
        );
        ensure!(
            output_capacity_frames > 0,
            "output ring capacity must be > 0 frames"
        );
        ensure!(
            input_capacity_frames * input_frame_size >= input_block_bytes,
            "input ring must hold at least one full resampler block"
        );
        ensure!(
            output_capacity_frames * output_frame_size >= output_block_bytes_cap,
            "output ring must hold at least one full resampler block"
        );

        let (input_producer, input_consumer) =
            RingBuffer::<u8>::new(input_capacity_frames * input_frame_size);
        let (output_producer, output_consumer) =
            RingBuffer::<u8>::new(output_capacity_frames * output_frame_size);

        Ok(Self {
            inner,
            input_producer,
            input_consumer,
            output_producer,
            output_consumer,
            process_block: vec![0u8; input_block_bytes],
            pop_block: Vec::new(),
            input_block_bytes,
            output_block_bytes_cap,
        })
    }

    /// Pushes as many input bytes as fit into the input ring.
    pub fn push_input(&mut self, data: &[u8]) -> usize {
        let (pushed, _) = self.input_producer.push_partial_slice(data);
        pushed.len()
    }

    /// Process all currently possible full blocks.
    ///
    /// Returns the number of blocks processed.
    pub fn process_available(&mut self) -> Result<usize> {
        let mut processed = 0usize;
        while self.input_consumer.slots() >= self.input_block_bytes
            && self.output_producer.slots() >= self.output_block_bytes_cap
        {
            if self.process_block.len() != self.input_block_bytes {
                self.process_block.resize(self.input_block_bytes, 0);
            }
            self.input_consumer
                .pop_entire_slice(&mut self.process_block)
                .map_err(|e| anyhow::anyhow!("input ring pop failed: {e}"))?;
            self.inner.process(&mut self.process_block)?;

            self.output_producer
                .push_entire_slice(&self.process_block)
                .map_err(|e| anyhow::anyhow!("output ring push failed: {e}"))?;
            processed += 1;
        }
        Ok(processed)
    }

    /// Pop resampled output as interleaved f32 samples.
    ///
    /// Returns the number of f32 samples written to `out`.
    pub fn pop_output_f32(&mut self, out: &mut [f32]) -> usize {
        let sample_count = out.len().min(self.output_consumer.slots() / 4);
        if sample_count == 0 {
            return 0;
        }
        let byte_count = sample_count * 4;
        self.pop_block.resize(byte_count, 0);
        let (popped, _) = self
            .output_consumer
            .pop_partial_slice(&mut self.pop_block[..byte_count]);
        let popped_samples = popped.len() / 4;
        for (dst, src) in out.iter_mut().take(popped_samples).zip(
            self.pop_block[..popped_samples * 4]
                .as_chunks::<4>()
                .0
                .iter(),
        ) {
            *dst = f32::from_le_bytes(*src);
        }
        popped_samples
    }

    /// Number of resampled output samples currently buffered.
    pub fn buffered_output_samples(&self) -> usize {
        self.output_consumer.slots() / 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_resampler(
        in_fmt: SampleFormat,
        out_fmt: SampleFormat,
        enc: SampleEncoding,
        frames: usize,
    ) -> Resampler {
        Resampler::new_if_needed(in_fmt, out_fmt, enc, frames)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn no_resampler_when_same_rate() {
        let fmt = SampleFormat::new(48000, 16, 2);
        let r = Resampler::new_if_needed(fmt, fmt, SampleEncoding::PcmInt, 480).unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn no_resampler_when_out_rate_zero() {
        let in_fmt = SampleFormat::new(48000, 16, 2);
        let out_fmt = SampleFormat::new(0, 16, 2);
        let r = Resampler::new_if_needed(in_fmt, out_fmt, SampleEncoding::PcmInt, 480).unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn creates_resampler_for_different_rates() {
        let in_fmt = SampleFormat::new(44100, 16, 2);
        let out_fmt = SampleFormat::new(48000, 16, 2);
        let r = Resampler::new_if_needed(in_fmt, out_fmt, SampleEncoding::PcmInt, 441).unwrap();
        assert!(r.is_some());
    }

    #[test]
    fn zero_channels_rejected() {
        let in_fmt = SampleFormat::new(44100, 16, 0);
        let out_fmt = SampleFormat::new(48000, 16, 0);
        let err = Resampler::new_if_needed(in_fmt, out_fmt, SampleEncoding::PcmInt, 441)
            .err()
            .expect("expected zero-channel error");
        assert!(err.to_string().contains("cannot resample 0 channels"));
    }

    #[test]
    fn output_contract_is_f32_and_target_rate() {
        let in_fmt = SampleFormat::new(44100, 16, 2);
        let out_fmt = SampleFormat::new(48000, 16, 7); // channels are intentionally ignored
        let r = make_resampler(in_fmt, out_fmt, SampleEncoding::PcmInt, 441);
        assert_eq!(r.output_encoding(), SampleEncoding::Float32);
        let sf = r.output_format();
        assert_eq!(sf.rate(), 48000);
        assert_eq!(sf.bits(), 32);
        assert_eq!(sf.channels(), 2);
    }

    #[test]
    fn resample_preserves_frame_ratio_across_blocks() {
        let in_fmt = SampleFormat::new(44100, 16, 2);
        let out_fmt = SampleFormat::new(48000, 16, 2);
        let frames = 441; // 10ms at 44100
        let mut r = make_resampler(in_fmt, out_fmt, SampleEncoding::PcmInt, frames);

        let mut total_frames = 0;
        for _ in 0..4 {
            let mut data = vec![0; frames * usize::from(in_fmt.frame_size())];
            r.process(&mut data).unwrap();
            assert_eq!(data.len() % 8, 0);
            total_frames += data.len() / 8;
        }
        assert_eq!(total_frames, 4 * 480);
    }

    #[test]
    fn unsupported_input_formats_are_rejected() {
        let out_fmt = SampleFormat::new(48000, 16, 2);
        for (bits, encoding) in [
            (0, SampleEncoding::PcmInt),
            (8, SampleEncoding::PcmInt),
            (16, SampleEncoding::Float32),
            (24, SampleEncoding::Float32),
        ] {
            let err =
                Resampler::new_if_needed(SampleFormat::new(44100, bits, 2), out_fmt, encoding, 441)
                    .err()
                    .expect("unsupported format");
            assert!(err.to_string().contains("unsupported resampler input"));
        }
    }

    #[test]
    fn tiny_input_blocks_are_rejected() {
        let input = SampleFormat::new(44100, 16, 2);
        let output = SampleFormat::new(48000, 16, 2);
        for size in [0, 1] {
            let err = Resampler::new_if_needed(input, output, SampleEncoding::PcmInt, size)
                .err()
                .expect("block too small");
            assert!(err.to_string().contains("at least 2 frames"));
        }
    }

    #[test]
    fn incorrect_complete_frame_counts_leave_input_unchanged() {
        let input = SampleFormat::new(44100, 16, 2);
        let output = SampleFormat::new(48000, 16, 2);
        let mut r = make_resampler(input, output, SampleEncoding::PcmInt, 441);
        for frames in [0, 440, 442] {
            let mut data = vec![7; frames * 4];
            assert!(r.process(&mut data).is_err());
            assert_eq!(data, vec![7; frames * 4]);
        }
    }

    #[test]
    fn resample_preserves_stereo_amplitude_for_each_encoding() {
        let output = SampleFormat::new(48000, 32, 2);
        for (bits, encoding, frame) in [
            (
                16,
                SampleEncoding::PcmInt,
                [8192_i16.to_le_bytes(), (-16384_i16).to_le_bytes()].concat(),
            ),
            (
                24,
                SampleEncoding::PcmInt,
                [2097152_i32.to_le_bytes(), (-4194304_i32).to_le_bytes()].concat(),
            ),
            (
                32,
                SampleEncoding::PcmInt,
                [536870912_i32.to_le_bytes(), (-1073741824_i32).to_le_bytes()].concat(),
            ),
            (
                32,
                SampleEncoding::Float32,
                [0.25_f32.to_le_bytes(), (-0.5_f32).to_le_bytes()].concat(),
            ),
        ] {
            let input = SampleFormat::new(44100, bits, 2);
            let mut r = make_resampler(input, output, encoding, 441);
            let mut data = frame.repeat(441);
            r.process(&mut data).unwrap();
            data = frame.repeat(441);
            r.process(&mut data).unwrap();
            let (frames, rest) = data.as_chunks::<8>();
            assert!(rest.is_empty() && !frames.is_empty());
            for stereo in frames {
                let (left, right) = stereo.split_at(4);
                assert!((f32::from_le_bytes(left.try_into().unwrap()) - 0.25).abs() < 0.001);
                assert!((f32::from_le_bytes(right.try_into().unwrap()) + 0.5).abs() < 0.001);
            }
        }
    }

    #[test]
    fn process_ignores_trailing_partial_frame_bytes() {
        let in_fmt = SampleFormat::new(44100, 16, 2);
        let out_fmt = SampleFormat::new(48000, 16, 2);
        let frames = 441;
        let mut r = make_resampler(in_fmt, out_fmt, SampleEncoding::PcmInt, frames);

        let mut exact = vec![0u8; frames * in_fmt.frame_size() as usize];
        let mut data = exact.clone();
        data.push(0xff);
        make_resampler(in_fmt, out_fmt, SampleEncoding::PcmInt, frames)
            .process(&mut exact)
            .unwrap();
        r.process(&mut data).unwrap();
        assert_eq!(data, exact);
    }

    #[test]
    fn resample_24bit_ignores_padding_byte() {
        let input = SampleFormat::new(44100, 24, 2);
        let output = SampleFormat::new(48000, 32, 2);
        let mut a = make_resampler(input, output, SampleEncoding::PcmInt, 441);
        let mut b = make_resampler(input, output, SampleEncoding::PcmInt, 441);

        let frame_with_zero_padding = [
            0x00, 0x00, 0x20, 0x00, // +0.25 with zero padding byte
            0x00, 0x00, 0xC0, 0x00, // -0.5 with zero padding byte
        ];
        let frame_with_noisy_padding = [
            0x00, 0x00, 0x20, 0x7F, // same +0.25 sample, different padding byte
            0x00, 0x00, 0xC0, 0x11, // same -0.5 sample, different padding byte
        ];

        let mut data_a = frame_with_zero_padding.repeat(441);
        let mut data_b = frame_with_noisy_padding.repeat(441);
        a.process(&mut data_a).unwrap();
        b.process(&mut data_b).unwrap();
        data_a = frame_with_zero_padding.repeat(441);
        data_b = frame_with_noisy_padding.repeat(441);
        a.process(&mut data_a).unwrap();
        b.process(&mut data_b).unwrap();

        let floats_a: Vec<f32> = data_a
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let floats_b: Vec<f32> = data_b
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        assert_eq!(floats_a.len(), floats_b.len());
        for (lhs, rhs) in floats_a.iter().zip(floats_b.iter()) {
            assert!((lhs - rhs).abs() < 1e-6);
        }
    }

    #[test]
    fn process_reuses_scratch_buffer_capacities() {
        let input = SampleFormat::new(44100, 16, 2);
        let output = SampleFormat::new(48000, 16, 2);
        let mut r = make_resampler(input, output, SampleEncoding::PcmInt, 441);
        let in_cap = r.input_scratch.capacity();
        let out_cap = r.output_scratch.capacity();

        for _ in 0..3 {
            let mut data = vec![0u8; 441 * usize::from(input.frame_size())];
            r.process(&mut data).unwrap();
        }

        assert_eq!(r.input_scratch.capacity(), in_cap);
        assert_eq!(r.output_scratch.capacity(), out_cap);
    }

    #[test]
    fn process_micro_loop_keeps_output_vec_capacity_stable() {
        let input = SampleFormat::new(44_100, 16, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut r = make_resampler(input, output, SampleEncoding::PcmInt, 441);
        let in_bytes = 441 * usize::from(input.frame_size());
        let expected_out_bytes = r.output_frames() * usize::from(r.output_format().frame_size());

        let mut block = vec![0u8; in_bytes];
        let mut cap = 0usize;
        for i in 0..200 {
            for (idx, b) in block.iter_mut().enumerate() {
                *b = idx.wrapping_add(i) as u8;
            }
            r.process(&mut block).unwrap();
            assert_eq!(block.len(), expected_out_bytes);
            if cap == 0 {
                cap = block.capacity();
                assert!(cap >= expected_out_bytes);
            } else {
                assert_eq!(
                    block.capacity(),
                    cap,
                    "output Vec capacity should remain stable in steady state"
                );
            }
            block.resize(in_bytes, 0);
        }
    }

    #[test]
    fn spsc_bridge_preserves_resampled_order_for_variable_push_pop_sizes() {
        let input = SampleFormat::new(44_100, 32, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut bridge = SpscResamplerBridge::new(
            make_resampler(input, output, SampleEncoding::Float32, 882),
            882 * 3,
            960 * 3,
        )
        .unwrap();
        let mut reference = make_resampler(input, output, SampleEncoding::Float32, 882);

        let source: Vec<u8> = (0..2_646)
            .flat_map(|i| [(i as f32 * 0.03).sin(), -(i as f32 * 0.07).cos()])
            .flat_map(f32::to_le_bytes)
            .collect();
        let expected: Vec<f32> = source
            .as_chunks::<{ 882 * 8 }>()
            .0
            .iter()
            .flat_map(|chunk| {
                let mut block = chunk.to_vec();
                reference.process(&mut block).unwrap();
                block
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(f32::from_le_bytes)
                    .collect::<Vec<_>>()
            })
            .collect();

        let mut cursor = 0usize;
        let mut actual = Vec::new();
        let mut sample_buf = vec![0.0f32; 257];
        let push_sizes = [13usize, 101, 2048, 77, 4096, 12, 1500];
        let mut push_idx = 0usize;

        while cursor < source.len() || bridge.buffered_output_samples() > 0 {
            if cursor < source.len() {
                let target = push_sizes[push_idx % push_sizes.len()];
                push_idx += 1;
                let end = (cursor + target).min(source.len());
                let pushed = bridge.push_input(&source[cursor..end]);
                cursor += pushed;
            }
            bridge.process_available().unwrap();
            loop {
                let got = bridge.pop_output_f32(&mut sample_buf);
                if got == 0 {
                    break;
                }
                actual.extend_from_slice(&sample_buf[..got]);
            }
        }

        assert_eq!(actual, expected);
    }

    #[test]
    fn spsc_bridge_micro_loop_keeps_internal_capacities_stable() {
        let input = SampleFormat::new(44_100, 16, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut bridge = SpscResamplerBridge::new(
            make_resampler(input, output, SampleEncoding::PcmInt, 441),
            441 * 3,
            480 * 3,
        )
        .unwrap();
        let process_cap = bridge.input_block_bytes.max(bridge.output_block_bytes_cap);
        let mut pop_cap = bridge.pop_block.capacity();
        let mut drain = vec![0.0f32; 128];

        let source_block = vec![0x11u8; 441 * usize::from(input.frame_size())];
        for _ in 0..100 {
            let mut cursor = 0usize;
            while cursor < source_block.len() {
                let pushed = bridge.push_input(&source_block[cursor..]);
                cursor += pushed;
                bridge.process_available().unwrap();
                while bridge.pop_output_f32(&mut drain) > 0 {}
            }
            bridge.process_available().unwrap();
            while bridge.pop_output_f32(&mut drain) > 0 {}
            assert_eq!(
                bridge.process_block.capacity(),
                process_cap,
                "process scratch capacity should settle at max input/output block bytes"
            );
            if pop_cap == 0 {
                pop_cap = bridge.pop_block.capacity();
                assert!(pop_cap > 0);
            } else {
                assert_eq!(
                    bridge.pop_block.capacity(),
                    pop_cap,
                    "pop scratch capacity should remain stable in steady state"
                );
            }
        }
    }

    #[test]
    fn spsc_bridge_requires_capacity_for_one_full_block() {
        let input = SampleFormat::new(44_100, 16, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let err = SpscResamplerBridge::new(
            make_resampler(input, output, SampleEncoding::PcmInt, 441),
            100,
            100,
        )
        .err()
        .expect("insufficient ring capacity must fail");
        assert!(
            err.to_string()
                .contains("must hold at least one full resampler block")
        );
    }

    #[cfg(feature = "adaptive-resampling")]
    #[test]
    fn adaptive_resampler_supports_ratio_nudging_and_fixed_output() {
        let input = SampleFormat::new(44_100, 32, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut r = AdaptiveResampler::new_if_needed(input, output, SampleEncoding::Float32, 512)
            .unwrap()
            .unwrap();
        let in_frames = r.input_frames();
        let mut block = Vec::with_capacity(in_frames * 8);
        for i in 0..in_frames {
            block.extend_from_slice(&(i as f32 * 0.01).sin().to_le_bytes());
            block.extend_from_slice(&(i as f32 * 0.02).cos().to_le_bytes());
        }

        r.set_ratio_relative(1.0001, true).unwrap();
        r.process(&mut block).unwrap();
        assert_eq!(block.len(), r.output_frames() * 2 * 4);
    }

    #[cfg(feature = "adaptive-resampling")]
    #[test]
    fn adaptive_resampler_rejects_out_of_bounds_ratio() {
        let input = SampleFormat::new(44_100, 32, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut r = AdaptiveResampler::new_if_needed(input, output, SampleEncoding::Float32, 512)
            .unwrap()
            .unwrap();
        assert!(r.set_ratio_relative(1.01, true).is_err());
    }

    #[cfg(feature = "adaptive-resampling")]
    #[test]
    fn adaptive_process_micro_loop_keeps_output_vec_capacity_stable() {
        let input = SampleFormat::new(44_100, 32, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut r = AdaptiveResampler::new_if_needed(input, output, SampleEncoding::Float32, 512)
            .unwrap()
            .unwrap();
        let mut block = Vec::new();
        let mut cap = 0usize;
        for i in 0..200 {
            let in_frames = r.input_frames();
            let in_bytes = in_frames * usize::from(input.frame_size());
            let expected_out_bytes = r.output_frames() * usize::from(output.frame_size());
            block.resize(in_bytes, 0);
            for (idx, b) in block.iter_mut().enumerate() {
                *b = idx.wrapping_add(i) as u8;
            }
            r.process(&mut block).unwrap();
            assert_eq!(block.len(), expected_out_bytes);
            if cap == 0 {
                cap = block.capacity();
                assert!(cap >= expected_out_bytes);
            } else {
                assert_eq!(block.capacity(), cap);
            }
        }
    }
}

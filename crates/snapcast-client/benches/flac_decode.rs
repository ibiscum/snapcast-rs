use std::hint::black_box;
use std::time::Instant;

use rusty_flac::Encoder;
use snapcast_client::decoder::{Decoder, flac};
use snapcast_proto::message::codec_header::CodecHeader;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const BLOCK_FRAMES: usize = 1_152;
const FIXTURE_FRAMES: usize = 8;
const WARMUP_ITERATIONS: usize = 100;
const ITERATIONS: usize = 2_000;
const ROUNDS: usize = 5;

struct Fixture {
    header: CodecHeader,
    frames: Vec<Vec<u8>>,
    samples: Vec<i32>,
}

fn generate_fixture() -> Fixture {
    let mut encoder = Encoder::new(SAMPLE_RATE, CHANNELS as u32, 16).unwrap();
    encoder.set_block_size(BLOCK_FRAMES as u32).unwrap();
    let header = CodecHeader {
        codec: "flac".into(),
        payload: encoder.stream_info_placeholder().stream_header(),
    };

    let mut noise = 0x1234_5678u32;
    let samples: Vec<i32> = (0..BLOCK_FRAMES * FIXTURE_FRAMES)
        .flat_map(|frame| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let triangle = (frame % 256) as i32;
            let triangle = if triangle < 128 {
                triangle
            } else {
                255 - triangle
            };
            let signal = (triangle - 64) * 400 + ((noise >> 24) as i32 - 128);
            [signal, -signal / 2]
        })
        .collect();
    encoder.push_interleaved(&samples).unwrap();
    let frames: Vec<_> = encoder
        .take_frames()
        .into_iter()
        .map(|frame| frame.data)
        .collect();
    assert_eq!(frames.len(), FIXTURE_FRAMES);
    Fixture {
        header,
        frames,
        samples,
    }
}

fn validate(decoder: &mut impl Decoder, fixture: &Fixture) {
    for (frame, expected) in fixture
        .frames
        .iter()
        .zip(fixture.samples.chunks_exact(BLOCK_FRAMES * CHANNELS))
    {
        let mut data = frame.clone();
        assert!(decoder.decode(&mut data).unwrap());
        assert_eq!(data.len(), expected.len() * 4);
        for (bytes, sample) in data.as_chunks::<4>().0.iter().zip(expected) {
            let actual = f32::from_le_bytes(*bytes);
            let expected = *sample as f32 / i16::MAX as f32;
            assert!((actual - expected).abs() < 1e-6);
        }
    }
}

fn run_iterations(decoder: &mut impl Decoder, fixture: &Fixture, iterations: usize) {
    for i in 0..iterations {
        let mut data = black_box(&fixture.frames[i % fixture.frames.len()]).clone();
        assert!(decoder.decode(&mut data).unwrap());
        black_box(data);
    }
}

fn benchmark(name: &str, mut decoder: impl Decoder, fixture: &Fixture) {
    validate(&mut decoder, fixture);
    run_iterations(&mut decoder, fixture, WARMUP_ITERATIONS);

    let mut per_frame_us = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let start = Instant::now();
        run_iterations(&mut decoder, fixture, ITERATIONS);
        per_frame_us.push(start.elapsed().as_secs_f64() * 1_000_000.0 / ITERATIONS as f64);
    }
    per_frame_us.sort_by(f64::total_cmp);
    let median = per_frame_us[ROUNDS / 2];
    let audio_us = BLOCK_FRAMES as f64 * 1_000_000.0 / f64::from(SAMPLE_RATE);
    println!(
        "{name}: median {median:.2} us/frame, {:.1}x realtime (min {:.2}, max {:.2} us/frame)",
        audio_us / median,
        per_frame_us[0],
        per_frame_us[ROUNDS - 1]
    );
}

fn main() {
    let fixture = generate_fixture();
    let encoded_bytes: usize = fixture.frames.iter().map(Vec::len).sum();
    println!(
        "Fixture: {FIXTURE_FRAMES} FLAC frames, {SAMPLE_RATE} Hz, 16-bit stereo, \
         {BLOCK_FRAMES} samples/channel/frame, {encoded_bytes} encoded bytes"
    );
    println!(
        "{ROUNDS} rounds of {ITERATIONS} frames after {WARMUP_ITERATIONS} warmup frames; \
         timing includes input cloning and output allocation"
    );
    benchmark(
        "flac-codec",
        flac::create(&fixture.header).unwrap(),
        &fixture,
    );
    #[cfg(feature = "flac-rusty-decode")]
    benchmark(
        "rusty_flac",
        flac::create_rusty(&fixture.header).unwrap(),
        &fixture,
    );
}

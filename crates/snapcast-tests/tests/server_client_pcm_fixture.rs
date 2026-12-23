use std::f32::consts::PI;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;

use snapcast_client::ClientEvent;
use snapcast_tests::{connect_client, expect_event, start_server};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const BITS_PER_SAMPLE: u16 = 16;
const DEFAULT_CODEC: &str = "flac";
const TONE_HZ: f32 = 1000.0;
const DURATION_SECS: u32 = 10;
const CHUNK_FRAMES: usize = 960; // 20 ms at 48 kHz

fn fixture_path() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("snapcast_fixture_{nanos}.pcm"))
}

fn write_stereo_pcm_fixture(path: &PathBuf) {
    let file = std::fs::File::create(path).expect("create fixture file");
    let mut writer = BufWriter::new(file);

    let total_frames = (SAMPLE_RATE * DURATION_SECS) as usize;
    let amp = 0.5_f32;

    for n in 0..total_frames {
        let t = n as f32 / SAMPLE_RATE as f32;
        let s = (amp * (2.0 * PI * TONE_HZ * t).sin() * i16::MAX as f32) as i16;
        let bytes = s.to_le_bytes();
        // Interleaved stereo: L, R with same sine sample.
        writer.write_all(&bytes).expect("write left sample");
        writer.write_all(&bytes).expect("write right sample");
    }

    writer.flush().expect("flush fixture file");
}

async fn stream_fixture_to_server(
    path: PathBuf,
    audio_tx: tokio::sync::mpsc::Sender<snapcast_server::AudioFrame>,
) {
    let file = std::fs::File::open(&path).expect("open fixture file");
    let mut reader = BufReader::new(file);

    let bytes_per_frame = CHANNELS * (BITS_PER_SAMPLE as usize / 8);
    let chunk_bytes = CHUNK_FRAMES * bytes_per_frame;
    let mut buf = vec![0_u8; chunk_bytes];

    let mut timestamp_usec: i64 = 1_000_000_000;
    let chunk_usecs: i64 = (CHUNK_FRAMES as i64 * 1_000_000) / SAMPLE_RATE as i64;

    loop {
        match reader.read_exact(&mut buf) {
            Ok(()) => {
                let mut samples = Vec::with_capacity(CHUNK_FRAMES * CHANNELS);
                for bytes in buf.chunks_exact(2) {
                    let s = i16::from_le_bytes([bytes[0], bytes[1]]);
                    samples.push(s as f32 / 32768.0);
                }

                audio_tx
                    .send(snapcast_server::AudioFrame {
                        data: snapcast_server::AudioData::F32(samples),
                        timestamp_usec,
                    })
                    .await
                    .expect("send audio frame to server");

                timestamp_usec += chunk_usecs;
            }
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => panic!("failed reading fixture: {err}"),
        }
    }
}

#[tokio::test]
async fn server_distributes_and_client_consumes_pcm_fixture() {
    let path = fixture_path();
    write_stereo_pcm_fixture(&path);

    let server = start_server().await;
    let mut client = connect_client(server.port).await;

    let sender_path = path.clone();
    let sender = tokio::spawn(stream_fixture_to_server(
        sender_path,
        server.audio_tx.clone(),
    ));

    let (host, port) = expect_event(&mut client.events, 2_000, |e| match e {
        ClientEvent::Connected { host, port } => Some((host, port)),
        _ => None,
    })
    .await;
    assert_eq!(host, "127.0.0.1");
    assert_eq!(port, server.port);

    let (buffer_ms, latency, volume, muted) =
        expect_event(&mut client.events, 2_000, |e| match e {
            ClientEvent::ServerSettings {
                buffer_ms,
                latency,
                volume,
                muted,
            } => Some((buffer_ms, latency, volume, muted)),
            _ => None,
        })
        .await;
    assert!(buffer_ms > 0, "expected positive server buffer");
    assert!(latency >= 0, "expected non-negative latency");
    assert!(volume <= 100, "expected bounded volume");
    assert!(!muted, "default server settings should not be muted");

    expect_event(&mut client.events, 10_000, |e| match e {
        ClientEvent::StreamStarted { codec, format } => {
            assert_eq!(codec, DEFAULT_CODEC, "unexpected default codec");
            assert_eq!(format.rate(), SAMPLE_RATE);
            assert_eq!(format.channels(), CHANNELS as u16);
            Some(())
        }
        _ => None,
    })
    .await;

    // Confirm the client actually receives audio decoded from the fixture.
    let mut received_samples = 0usize;
    let target_samples = SAMPLE_RATE as usize * CHANNELS; // >= 1 second interleaved
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);

    while received_samples < target_samples {
        let frame = tokio::time::timeout_at(deadline, client.audio_rx.recv())
            .await
            .expect("timed out waiting for decoded audio")
            .expect("audio channel closed");

        assert_eq!(frame.sample_rate, SAMPLE_RATE);
        assert_eq!(frame.channels, CHANNELS as u16);
        assert!(
            frame.samples.iter().all(|s| (-1.0..=1.0).contains(s)),
            "decoded sample out of normalized range"
        );
        received_samples += frame.samples.len();
    }

    // Full 10s playout is still real-time; waiting for complete drain can make
    // CI slower and occasionally flaky. Once we've proven decoded fixture audio
    // is flowing end-to-end, stop the sender task.
    sender.abort();
    match sender.await {
        Ok(()) => {}
        Err(join_err) => assert!(
            join_err.is_cancelled(),
            "fixture sender task failed unexpectedly: {join_err}"
        ),
    }

    client
        .cmd
        .send(snapcast_client::ClientCommand::Stop)
        .await
        .expect("failed to send stop command");

    std::fs::remove_file(&path).expect("failed to remove fixture file");
}

#[test]
fn stereo_pcm_fixture_has_expected_size_and_layout() {
    let path = fixture_path();
    write_stereo_pcm_fixture(&path);

    let file_size = std::fs::metadata(&path).expect("fixture metadata").len();
    let expected_size =
        SAMPLE_RATE as u64 * DURATION_SECS as u64 * CHANNELS as u64 * (BITS_PER_SAMPLE as u64 / 8);
    assert_eq!(file_size, expected_size, "unexpected fixture byte size");

    let mut first_bytes = [0u8; 8];
    let mut file = std::fs::File::open(&path).expect("open fixture");
    file.read_exact(&mut first_bytes)
        .expect("read first two stereo frames");

    let l0 = i16::from_le_bytes([first_bytes[0], first_bytes[1]]);
    let r0 = i16::from_le_bytes([first_bytes[2], first_bytes[3]]);
    let l1 = i16::from_le_bytes([first_bytes[4], first_bytes[5]]);
    let r1 = i16::from_le_bytes([first_bytes[6], first_bytes[7]]);

    assert_eq!(l0, 0, "first left sample should be sine(0)");
    assert_eq!(r0, 0, "first right sample should be sine(0)");
    assert_eq!(
        l1, r1,
        "fixture should duplicate mono tone to both channels"
    );

    std::fs::remove_file(&path).expect("failed to remove fixture file");
}

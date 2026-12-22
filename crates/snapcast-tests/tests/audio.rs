use snapcast_client::ClientEvent;
use snapcast_server::ServerEvent;
use snapcast_tests::{connect_client, expect_event, start_server};
#[cfg(feature = "flac-rusty")]
use snapcast_tests::start_server_with_config;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

#[tokio::test]
async fn server_sees_client_connect_and_disconnect() {
    let mut server = start_server().await;
    let client = connect_client(server.port).await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(2000);
    let client_id = loop {
        match tokio::time::timeout_at(deadline, server.events.recv()).await {
            Ok(Some(ServerEvent::ClientConnected { id, .. })) => break id,
            Ok(Some(_)) => continue,
            _ => panic!("Timed out waiting for ClientConnected"),
        }
    };
    assert!(!client_id.is_empty());

    client
        .cmd
        .send(snapcast_client::ClientCommand::Stop)
        .await
        .expect("failed to send stop command");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(2000);
    loop {
        match tokio::time::timeout_at(deadline, server.events.recv()).await {
            Ok(Some(ServerEvent::ClientDisconnected { id })) if id == client_id => break,
            Ok(Some(_)) => continue,
            _ => panic!("Timed out waiting for ClientDisconnected"),
        }
    }
}

async fn assert_audio_round_trip(server: snapcast_tests::TestServer) {
    let mut client = connect_client(server.port).await;

    let (codec, format) = expect_event(&mut client.events, 2000, |e| match e {
        ClientEvent::StreamStarted { codec, format } => Some((codec, format)),
        _ => None,
    })
    .await;
    assert_eq!(codec, "flac");
    assert_eq!(format.rate(), SAMPLE_RATE);
    assert_eq!(format.channels(), CHANNELS);

    expect_event(&mut client.events, 10_000, |e| match e {
        ClientEvent::TimeSyncComplete { .. } => Some(()),
        _ => None,
    })
    .await;

    let samples: Vec<f32> = (0..960).map(|i| (i as f32 / 960.0) * 2.0 - 1.0).collect();
    let mut ts = 1_000_000_000;
    for _ in 0..20 {
        server
            .audio_tx
            .send(snapcast_server::AudioFrame {
                data: snapcast_server::AudioData::F32(samples.clone()),
                timestamp_usec: ts,
            })
            .await
            .unwrap();
        ts += 10_000;
    }

    let mut total_samples = 0;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while total_samples < 9600 {
        let frame = tokio::time::timeout_at(deadline, client.audio_rx.recv())
            .await
            .expect("Timed out waiting for audio frame")
            .expect("Audio channel closed");
        total_samples += frame.samples.len();
        assert_eq!(frame.sample_rate, SAMPLE_RATE);
        assert_eq!(frame.channels, CHANNELS);
        assert!(!frame.samples.is_empty(), "decoded frame had no samples");
    }
    assert!(total_samples >= 9600);
}

#[tokio::test]
async fn audio_round_trip() {
    let server = start_server().await;
    assert_audio_round_trip(server).await;
}

#[cfg(feature = "flac-rusty")]
#[tokio::test]
async fn audio_round_trip_with_flac_rusty_server_codec() {
    let server = start_server_with_config(snapcast_server::ServerConfig {
        codec: "flac-rusty".to_string(),
        sample_format: "48000:16:2".to_string(),
        ..snapcast_server::ServerConfig::default()
    })
    .await;
    assert_audio_round_trip(server).await;
}

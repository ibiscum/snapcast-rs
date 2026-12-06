use snapcast_client::ClientEvent;
use snapcast_tests::{connect_client, expect_event, start_server};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

#[tokio::test]
async fn client_connects_and_receives_settings() {
    let server = start_server().await;
    let mut client = connect_client(server.port).await;

    // Client should receive Connected + ServerSettings
    let (host, port) = expect_event(&mut client.events, 2000, |e| match e {
        ClientEvent::Connected { host, port } => Some((host, port)),
        _ => None,
    })
    .await;
    assert_eq!(host, "127.0.0.1");
    assert_eq!(port, server.port);

    let (buffer_ms, latency, volume, muted) = expect_event(&mut client.events, 2000, |e| match e {
        ClientEvent::ServerSettings {
            buffer_ms,
            latency,
            volume,
            muted,
        } => Some((buffer_ms, latency, volume, muted)),
        _ => None,
    })
    .await;

    assert!(buffer_ms > 0);
    assert!(latency >= 0);
    assert!(volume <= 100);
    assert!(!muted);
}

#[tokio::test]
async fn client_receives_codec_header() {
    let server = start_server().await;
    let mut client = connect_client(server.port).await;

    expect_event(&mut client.events, 2000, |e| match e {
        ClientEvent::StreamStarted { codec, format } => {
            assert_eq!(codec, "flac");
            assert_eq!(format.rate(), SAMPLE_RATE);
            assert_eq!(format.channels(), CHANNELS);
            Some(())
        }
        _ => None,
    })
    .await;
}

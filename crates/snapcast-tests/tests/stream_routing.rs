use snapcast_client::ClientEvent;
use snapcast_server::{AudioData, AudioFrame, ServerCommand, ServerEvent};
use snapcast_tests::{connect_client, expect_event, spawn_serving};
use tokio::sync::mpsc;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const DEFAULT_CODEC: &str = "flac";

/// Start a server with two streams.
async fn start_two_stream_server() -> TwoStreamServer {
    let (mut server, events) = snapcast_server::SnapServer::new(Default::default());
    let stream_a = server.add_stream("stream_a");
    let stream_b = server.add_stream("stream_b");
    let cmd = server.command_sender();
    let port = spawn_serving(server).await;
    TwoStreamServer {
        events,
        stream_a,
        stream_b,
        cmd,
        port,
    }
}

struct TwoStreamServer {
    events: mpsc::Receiver<ServerEvent>,
    stream_a: mpsc::Sender<AudioFrame>,
    stream_b: mpsc::Sender<AudioFrame>,
    cmd: mpsc::Sender<ServerCommand>,
    port: u16,
}

fn silence_frame(timestamp_usec: i64) -> AudioFrame {
    AudioFrame {
        data: AudioData::F32(vec![0.0; 960]),
        timestamp_usec,
    }
}

fn tone_frame(timestamp_usec: i64) -> AudioFrame {
    AudioFrame {
        data: AudioData::F32((0..960).map(|i| (i as f32 / 960.0) * 2.0 - 1.0).collect()),
        timestamp_usec,
    }
}

/// Helper: get server status and find the group containing a client.
async fn get_client_group(cmd: &mpsc::Sender<ServerCommand>, client_id: &str) -> (String, String) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    cmd.send(ServerCommand::GetStatus { response_tx: tx })
        .await
        .unwrap();
    let status = rx.await.unwrap();
    for group in &status.server.groups {
        for client in &group.clients {
            if client.id == client_id {
                return (group.id.clone(), group.stream_id.clone());
            }
        }
    }
    panic!("Client {client_id} not found in any group");
}

/// Helper: wait for server ClientConnected event.
async fn wait_for_connect(events: &mut mpsc::Receiver<ServerEvent>) -> String {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ServerEvent::ClientConnected { id, .. })) => return id,
            Ok(Some(_)) => continue,
            _ => panic!("Timed out waiting for ClientConnected"),
        }
    }
}

/// Helper: wait (event-driven, no sleep) for a specific server event, so a
/// command's effect is observed before the following assertion runs.
async fn wait_for_server_event<F>(events: &mut mpsc::Receiver<ServerEvent>, mut pred: F)
where
    F: FnMut(&ServerEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ev)) if pred(&ev) => return,
            Ok(Some(_)) => continue,
            _ => panic!("Timed out waiting for server event"),
        }
    }
}

async fn wait_for_client_ready(events: &mut mpsc::Receiver<ClientEvent>, expected_port: u16) {
    let (host, port) = expect_event(events, 2000, |e| match e {
        ClientEvent::Connected { host, port } => Some((host, port)),
        _ => None,
    })
    .await;
    assert_eq!(host, "127.0.0.1");
    assert_eq!(port, expected_port);

    let (buffer_ms, latency, volume, muted) = expect_event(events, 2000, |e| match e {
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

    expect_event(events, 2000, |e| match e {
        ClientEvent::StreamStarted { codec, format } => {
            assert_eq!(codec, DEFAULT_CODEC);
            assert_eq!(format.rate(), SAMPLE_RATE);
            assert_eq!(format.channels(), CHANNELS);
            Some(())
        }
        _ => None,
    })
    .await;
}

async fn drain_audio_for(
    audio_rx: &mut mpsc::Receiver<snapcast_client::AudioFrame>,
    quiet_ms: u64,
) -> usize {
    let mut total = 0usize;
    loop {
        match tokio::time::timeout(
            std::time::Duration::from_millis(quiet_ms),
            audio_rx.recv(),
        )
        .await
        {
            Ok(Some(frame)) => {
                assert_eq!(frame.sample_rate, SAMPLE_RATE);
                assert_eq!(frame.channels, CHANNELS);
                total += frame.samples.len();
            }
            Ok(None) | Err(_) => return total,
        }
    }
}

#[tokio::test]
async fn client_receives_audio_only_from_assigned_stream() {
    let mut server = start_two_stream_server().await;
    let mut client = connect_client(server.port).await;

    // Wait for client to connect and complete the default handshake.
    let client_id = wait_for_connect(&mut server.events).await;
    wait_for_client_ready(&mut client.events, server.port).await;

    // Client is in group assigned to stream_a (first stream = default)
    let (group_id, stream_id) = get_client_group(&server.cmd, &client_id).await;
    assert_eq!(stream_id, "stream_a");

    // Exercise the pipeline: when assigned to stream_a, audio from stream_a
    // should be decoded.
    let mut ts = 1_000_000_000_i64;
    for _ in 0..8 {
        server
            .stream_a
            .send(tone_frame(ts))
            .await
            .expect("failed sending stream_a tone frame");
        server
            .stream_b
            .send(silence_frame(ts))
            .await
            .expect("failed sending stream_b silence frame");
        ts += 10_000;
    }
    let pre_switch_samples = drain_audio_for(&mut client.audio_rx, 400).await;
    assert!(
        pre_switch_samples > 0,
        "client assigned to stream_a should decode stream_a audio"
    );

    // Switch client's group to stream_b and wait for the routing change to apply.
    server
        .cmd
        .send(ServerCommand::SetGroupStream {
            group_id: group_id.clone(),
            stream_id: "stream_b".into(),
        })
        .await
        .expect("failed to send SetGroupStream command");
    wait_for_server_event(&mut server.events, |e| {
        matches!(
            e,
            ServerEvent::GroupStreamChanged {
                group_id: changed_gid,
                stream_id
            } if changed_gid == &group_id && stream_id == "stream_b"
        )
    })
    .await;

    // Verify the switch happened
    let (_, new_stream) = get_client_group(&server.cmd, &client_id).await;
    assert_eq!(new_stream, "stream_b");

    // Drain any in-flight frames from the old routing path before validating
    // post-switch behavior.
    let _ = drain_audio_for(&mut client.audio_rx, 300).await;

    // After switch, stream_b audio should reach the client.
    for _ in 0..8 {
        server
            .stream_b
            .send(tone_frame(ts))
            .await
            .expect("failed sending stream_b tone frame");
        server
            .stream_a
            .send(silence_frame(ts))
            .await
            .expect("failed sending stream_a silence frame");
        ts += 10_000;
    }
    let post_switch_samples = drain_audio_for(&mut client.audio_rx, 400).await;
    assert!(
        post_switch_samples > 0,
        "client assigned to stream_b should decode stream_b audio"
    );

    // Verify cross-stream isolation after switch: sending only stream_a frames
    // should not deliver audio to a client now assigned to stream_b.
    for _ in 0..8 {
        server
            .stream_a
            .send(tone_frame(ts))
            .await
            .expect("failed sending stream_a tone frame");
        ts += 10_000;
    }
    let isolated_samples = drain_audio_for(&mut client.audio_rx, 300).await;
    assert_eq!(
        isolated_samples, 0,
        "client assigned to stream_b must not receive stream_a-only audio"
    );
}

#[tokio::test]
async fn muted_client_receives_no_audio() {
    let mut server = start_two_stream_server().await;
    let mut client = connect_client(server.port).await;

    let client_id = wait_for_connect(&mut server.events).await;
    wait_for_client_ready(&mut client.events, server.port).await;

    // Mute the client
    server
        .cmd
        .send(ServerCommand::SetClientVolume {
            client_id: client_id.clone(),
            volume: 0,
            muted: true,
        })
        .await
        .expect("failed to send SetClientVolume mute command");
    wait_for_server_event(&mut server.events, |e| {
        matches!(e, ServerEvent::ClientVolumeChanged { muted: true, .. })
    })
    .await;

    // Send audio — muted client should not receive chunks (server skips sending).
    let mut ts = 2_000_000_000_i64;
    for _ in 0..8 {
        server
            .stream_a
            .send(tone_frame(ts))
            .await
            .expect("failed sending muted-phase tone frame");
        ts += 10_000;
    }
    let muted_samples = drain_audio_for(&mut client.audio_rx, 300).await;
    assert_eq!(muted_samples, 0, "muted client should receive no decoded audio");

    // Unmute
    server
        .cmd
        .send(ServerCommand::SetClientVolume {
            client_id: client_id.clone(),
            volume: 100,
            muted: false,
        })
        .await
        .expect("failed to send SetClientVolume unmute command");
    wait_for_server_event(&mut server.events, |e| {
        matches!(e, ServerEvent::ClientVolumeChanged { muted: false, .. })
    })
    .await;

    // Audio should flow again.
    for _ in 0..8 {
        server
            .stream_a
            .send(tone_frame(ts))
            .await
            .expect("failed sending unmuted-phase tone frame");
        ts += 10_000;
    }
    let unmuted_samples = drain_audio_for(&mut client.audio_rx, 400).await;
    assert!(
        unmuted_samples > 0,
        "unmuted client should resume receiving decoded audio"
    );
}

#[test]
fn frame_builders_follow_expected_pcm_shape() {
    let tone = tone_frame(123);
    let silence = silence_frame(456);

    assert_eq!(tone.timestamp_usec, 123);
    assert_eq!(silence.timestamp_usec, 456);

    let AudioData::F32(tone_samples) = tone.data else {
        panic!("tone_frame should produce f32 audio");
    };
    let AudioData::F32(silence_samples) = silence.data else {
        panic!("silence_frame should produce f32 audio");
    };

    assert_eq!(tone_samples.len(), 960);
    assert!(tone_samples.iter().all(|s| (-1.0..1.0).contains(s)));
    assert_eq!(silence_samples.len(), 960);
    assert!(silence_samples.iter().all(|s| *s == 0.0));
}

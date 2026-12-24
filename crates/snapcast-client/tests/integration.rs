//! End-to-end integration test against a real C++ snapserver.
//!
//! Requires `snapserver` in PATH.
//! Run with: cargo test --test integration -- --ignored

use std::process::{Child, Command};
use std::time::Duration;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use std::{net::TcpStream, path::PathBuf};

use snapcast_client::connection::TcpConnection;
use snapcast_proto::MessageType;
use snapcast_proto::message::factory::MessagePayload;
use snapcast_proto::message::hello::Hello;
use snapcast_proto::message::time::Time;

const SNAPSERVER_PORT: u16 = 11704;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const RECV_TIMEOUT: Duration = Duration::from_secs(5);

struct SnapserverGuard {
    child: Child,
    fifo_path: PathBuf,
    config_path: PathBuf,
}

impl SnapserverGuard {
    fn start() -> Option<Self> {
        let unique = format!(
            "{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos()
        );
        let fifo_path = std::env::temp_dir().join(format!("snapcast_rs_test_fifo_{unique}"));
        let config_path = std::env::temp_dir().join(format!("snapcast_rs_test_conf_{unique}.conf"));
        let fifo_path_str = fifo_path.to_str()?;
        let config_path_str = config_path.to_str()?;
        let config = format!(
            "[stream]\n\
             port = {SNAPSERVER_PORT}\n\
             source = pipe://{fifo_path_str}?name=test\n\
             [http]\n\
             enabled = false\n\
             [logging]\n\
             sink = null\n"
        );
        std::fs::write(&config_path, config).ok()?;
        let mkfifo_status = std::process::Command::new("mkfifo")
            .arg(&fifo_path)
            .status()
            .ok()?;
        if !mkfifo_status.success() {
            return None;
        }

        let child = Command::new("snapserver")
            .args(["-c", config_path_str])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;

        let deadline = Instant::now() + STARTUP_TIMEOUT;
        while Instant::now() < deadline {
            if TcpStream::connect(("127.0.0.1", SNAPSERVER_PORT)).is_ok() {
                return Some(Self {
                    child,
                    fifo_path,
                    config_path,
                });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for SnapserverGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.fifo_path);
        let _ = std::fs::remove_file(&self.config_path);
    }
}

fn make_hello(id_suffix: &str) -> Hello {
    Hello {
        mac: "aa:bb:cc:dd:ee:ff".into(),
        host_name: "integration-test".into(),
        version: "0.1.0".into(),
        client_name: "snapclient-rs-test".into(),
        os: "test".into(),
        arch: "x86_64".into(),
        instance: 1,
        id: format!("aa:bb:cc:dd:ee:ff#{id_suffix}"),
        snap_stream_protocol_version: 2,
        auth: None,
    }
}

async fn recv_with_timeout(
    conn: &mut TcpConnection,
) -> snapcast_proto::message::factory::TypedMessage {
    tokio::time::timeout(RECV_TIMEOUT, conn.recv())
        .await
        .expect("timeout")
        .expect("recv failed")
}

async fn start_server_and_connect(id_suffix: &str) -> (SnapserverGuard, TcpConnection) {
    let server = SnapserverGuard::start().expect("snapserver not found");
    let mut conn = TcpConnection::new("127.0.0.1", SNAPSERVER_PORT);
    conn.connect().await.expect("connect failed");
    conn.send(
        MessageType::Hello,
        &MessagePayload::Hello(make_hello(id_suffix)),
    )
    .await
    .expect("send failed");
    (server, conn)
}

#[tokio::test]
#[ignore]
async fn hello_handshake() {
    let (_server, mut conn) = start_server_and_connect("hello").await;
    let response = recv_with_timeout(&mut conn).await;

    match response.payload {
        MessagePayload::ServerSettings(ss) => {
            eprintln!(
                "ServerSettings: buffer={}ms, volume={}, muted={}",
                ss.buffer_ms, ss.volume, ss.muted
            );
            assert!(ss.buffer_ms > 0);
            assert!(ss.volume <= 100);
        }
        MessagePayload::Error(e) => panic!("Error: {} ({})", e.error, e.code),
        _ => panic!("Unexpected: {:?}", response.base.msg_type),
    }
}

#[tokio::test]
#[ignore]
async fn time_sync() {
    let (_server, mut conn) = start_server_and_connect("time").await;
    let _ = recv_with_timeout(&mut conn).await;

    // Time sync
    conn.send(MessageType::Time, &MessagePayload::Time(Time::new()))
        .await
        .unwrap();

    for _ in 0..10 {
        let response = recv_with_timeout(&mut conn).await;

        if let MessagePayload::Time(t) = response.payload {
            let latency_usec = t.latency.sec as i64 * 1_000_000 + t.latency.usec as i64;
            eprintln!("Time sync latency: {}us", latency_usec);
            return;
        }
        eprintln!("Skipping {:?}", response.base.msg_type);
    }
    panic!("never received Time response");
}

#[tokio::test]
#[ignore]
async fn receives_codec_header() {
    let (_server, mut conn) = start_server_and_connect("codec").await;

    // Read ServerSettings, then CodecHeader
    let mut got_codec = false;
    for _ in 0..5 {
        let msg = recv_with_timeout(&mut conn).await;

        match msg.payload {
            MessagePayload::CodecHeader(ch) => {
                eprintln!(
                    "CodecHeader: codec={}, payload={}B",
                    ch.codec,
                    ch.payload.len()
                );
                assert!(["pcm", "flac", "ogg", "opus"].contains(&ch.codec.as_str()));
                assert!(!ch.payload.is_empty());
                got_codec = true;
                break;
            }
            MessagePayload::ServerSettings(ss) => {
                eprintln!("ServerSettings: buffer={}ms (continuing...)", ss.buffer_ms);
            }
            _ => eprintln!("Got {:?} (continuing...)", msg.base.msg_type),
        }
    }
    assert!(got_codec, "never received CodecHeader");
}

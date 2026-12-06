use snapcast_client::{ClientConfig, ClientEvent, SnapClient};
use snapcast_server::auth::{Role, StaticAuthValidator, User};
use snapcast_server::{ServerConfig, SnapServer};
use snapcast_tests::spawn_serving;
use std::sync::Arc;
use tokio::sync::mpsc;

const EVENT_TIMEOUT_MS: u64 = 2_000;

fn auth_server_config() -> ServerConfig {
    ServerConfig {
        auth: Some(Arc::new(StaticAuthValidator::new(
            vec![User {
                name: "player".into(),
                password: "secret".into(),
                role: "streaming".into(),
            }],
            vec![Role {
                name: "streaming".into(),
                permissions: vec!["Streaming".into()],
            }],
        ))),
        ..ServerConfig::default()
    }
}

fn spawn_client(config: ClientConfig) -> (
    mpsc::Receiver<ClientEvent>,
    mpsc::Sender<snapcast_client::ClientCommand>,
    tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    let (mut client, events, _audio_rx) = SnapClient::new(config);
    let cmd = client.command_sender();
    let task = tokio::spawn(async move { client.run().await });
    (events, cmd, task)
}

async fn stop_client(
    cmd: mpsc::Sender<snapcast_client::ClientCommand>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    cmd.send(snapcast_client::ClientCommand::Stop)
        .await
        .expect("failed to send stop command");
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("client task did not stop in time")
        .expect("client task panicked");
    result.expect("client task returned error");
}

#[tokio::test]
async fn auth_success() {
    let (mut server, _events) = SnapServer::new(auth_server_config());
    let _audio_tx = server.add_stream("default");
    let port = spawn_serving(server).await;

    use base64::Engine;
    let creds = base64::engine::general_purpose::STANDARD.encode("player:secret");

    let config = ClientConfig {
        host: "127.0.0.1".into(),
        port,
        auth: Some(snapcast_client::config::Auth {
            scheme: "Basic".into(),
            param: creds,
        }),
        ..ClientConfig::default()
    };
    let (mut events, cmd, task) = spawn_client(config);

    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(EVENT_TIMEOUT_MS);
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ClientEvent::ServerSettings { .. })) => break, // success
            Ok(Some(_)) => continue,
            _ => panic!("Auth should have succeeded — timed out"),
        }
    }

    stop_client(cmd, task).await;
}

#[tokio::test]
async fn auth_rejection() {
    let (mut server, _events) = SnapServer::new(auth_server_config());
    let _audio_tx = server.add_stream("default");
    let port = spawn_serving(server).await;

    use base64::Engine;
    let creds = base64::engine::general_purpose::STANDARD.encode("player:wrong");

    let config = ClientConfig {
        host: "127.0.0.1".into(),
        port,
        auth: Some(snapcast_client::config::Auth {
            scheme: "Basic".into(),
            param: creds,
        }),
        ..ClientConfig::default()
    };
    let (mut events, cmd, task) = spawn_client(config);

    // Client should get Disconnected (server sends Error and drops connection)
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(EVENT_TIMEOUT_MS);
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ClientEvent::Disconnected { reason })) => {
                assert!(
                    reason.contains("Wrong password"),
                    "Expected auth rejection, got: {reason}"
                );
                break;
            }
            Ok(Some(ClientEvent::ServerSettings { .. })) => {
                panic!("Should not have received ServerSettings with wrong password");
            }
            Ok(Some(_)) => continue,
            _ => panic!("Timed out waiting for auth rejection"),
        }
    }

    stop_client(cmd, task).await;
}

#[tokio::test]
async fn auth_required_rejection_without_credentials() {
    let (mut server, _events) = SnapServer::new(auth_server_config());
    let _audio_tx = server.add_stream("default");
    let port = spawn_serving(server).await;

    let config = ClientConfig {
        host: "127.0.0.1".into(),
        port,
        auth: None,
        ..ClientConfig::default()
    };
    let (mut events, cmd, task) = spawn_client(config);

    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(EVENT_TIMEOUT_MS);
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ClientEvent::Disconnected { reason })) => {
                assert!(
                    reason.contains("Authentication required"),
                    "Expected missing-credentials rejection, got: {reason}"
                );
                break;
            }
            Ok(Some(ClientEvent::ServerSettings { .. })) => {
                panic!("Should not have received ServerSettings without credentials");
            }
            Ok(Some(_)) => continue,
            _ => panic!("Timed out waiting for missing-credentials rejection"),
        }
    }

    stop_client(cmd, task).await;
}

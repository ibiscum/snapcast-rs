mod auth;
mod config;
mod control;
mod http;
mod jsonrpc;
mod notify;
mod stream;

use clap::{CommandFactory, FromArgMatches, Parser};
use snapcast_server::{ServerCommand, ServerEvent, SnapServer};
use std::collections::HashMap;

const CODEC_FLAC_RUSTY: &str = "flac-rusty";

/// JSON-RPC event forwarded from control/HTTP handlers to the binary's event loop.
#[derive(Debug)]
pub(crate) enum ControlEvent {
    /// Unrecognized JSON-RPC method or registered notification.
    JsonRpc {
        /// Control client that sent the request.
        client_id: String,
        /// The full JSON-RPC request object.
        request: serde_json::Value,
        /// Response channel (`Some` for methods, `None` for notifications).
        response_tx: Option<tokio::sync::oneshot::Sender<serde_json::Value>>,
    },
}

/// Snapcast server — synchronized multiroom audio server.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// Config file path
    #[arg(short, long, default_value = "/etc/snapserver.conf")]
    config: String,

    /// TCP port for binary protocol (client connections)
    #[arg(long)]
    stream_port: Option<u16>,

    /// Bind address for binary protocol (client connections)
    #[arg(long)]
    stream_bind_address: Option<String>,

    /// TCP port for JSON-RPC control
    #[arg(long)]
    control_port: Option<u16>,

    /// Bind address for JSON-RPC control
    #[arg(long)]
    control_bind_address: Option<String>,

    /// HTTP port for JSON-RPC + Snapweb
    #[arg(long)]
    http_port: Option<u16>,

    /// Bind address for HTTP JSON-RPC + Snapweb
    #[arg(long)]
    http_bind_address: Option<String>,

    /// Path to Snapweb static files
    #[arg(long)]
    doc_root: Option<String>,

    /// Audio buffer size in milliseconds
    #[arg(long)]
    buffer: Option<u32>,

    /// Default codec: f32lz4, f32lz4e, pcm, flac, flac-rusty, opus, ogg
    #[arg(long)]
    codec: Option<String>,

    /// Default sample format
    #[arg(long)]
    sampleformat: Option<String>,

    /// Pre-shared key for f32lz4e encryption (overrides default key)
    #[cfg(feature = "encryption")]
    #[arg(long)]
    encryption_psk: Option<String>,

    /// Stream source URI (can be specified multiple times)
    #[arg(long = "source")]
    sources: Vec<String>,

    /// Require authentication on the control/HTTP/WebSocket APIs
    #[arg(long = "auth")]
    auth: bool,

    /// Secret used to sign/verify control-API auth tokens (required with --auth)
    #[arg(long = "auth-secret")]
    auth_secret: Option<String>,

    /// Disable mDNS advertisement
    #[cfg(feature = "mdns")]
    #[arg(long = "mdns-disable")]
    mdns_disable: bool,

    /// mDNS service name (default: Snapserver)
    #[cfg(feature = "mdns")]
    #[arg(long)]
    mdns_name: Option<String>,

    /// Log filter
    #[arg(long, default_value = "info")]
    logfilter: String,
}

fn parse_cli_with_build_info() -> Cli {
    let version: &'static str = Box::leak(version_with_compile_options().into_boxed_str());
    let mut cmd = Cli::command();
    cmd = cmd.version(version).long_version(version);
    let matches = cmd.get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
}

fn version_with_compile_options() -> String {
    let options = compile_time_options();
    if options.is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        format!(
            "{}\ncompile-time options: {}",
            env!("CARGO_PKG_VERSION"),
            options.join(", ")
        )
    }
}

fn compile_time_options() -> Vec<&'static str> {
    let mut options = Vec::new();
    #[cfg(feature = "flac")]
    options.push("feature=flac");
    #[cfg(feature = "flac-rusty")]
    options.push("feature=flac-rusty");
    #[cfg(feature = "opus")]
    options.push("feature=opus");
    #[cfg(feature = "vorbis")]
    options.push("feature=vorbis");
    #[cfg(feature = "f32lz4")]
    options.push("feature=f32lz4");
    #[cfg(feature = "mdns")]
    options.push("feature=mdns");
    #[cfg(feature = "custom-protocol")]
    options.push("feature=custom-protocol");
    #[cfg(feature = "encryption")]
    options.push("feature=encryption");
    options
}

fn compute_stream_chunk_frames(
    codec: &str,
    format: snapcast_proto::SampleFormat,
) -> anyhow::Result<usize> {
    // FLAC level 0-2: 1152 frames, level 3+: 4096 frames
    // Others: 20ms worth of frames at the configured sample rate.
    const FLAC_BLOCK_FRAMES: usize = 1152;
    const DEFAULT_CHUNK_MS: usize = 20;
    if codec == snapcast_proto::CODEC_FLAC || codec == CODEC_FLAC_RUSTY {
        return Ok(FLAC_BLOCK_FRAMES);
    }

    let chunk_frames = (format.rate() as usize)
        .checked_mul(DEFAULT_CHUNK_MS)
        .ok_or_else(|| anyhow::anyhow!("stream chunk frame computation overflow"))?
        / 1000;
    anyhow::ensure!(
        chunk_frames > 0,
        "stream sample rate {} is too low for 20ms chunking",
        format.rate()
    );
    Ok(chunk_frames)
}

fn main() -> anyhow::Result<()> {
    let cli = parse_cli_with_build_info();

    tracing_subscriber::fmt()
        .with_env_filter(&cli.logfilter)
        .init();

    // Load config file, then merge CLI overrides
    #[cfg(feature = "mdns")]
    let mdns_disable = cli.mdns_disable;
    #[cfg(feature = "mdns")]
    let mdns_name = cli.mdns_name.clone();
    let file_config = config::parse_config_file(&cli.config)?;
    let server_config = config::merge_cli(
        file_config,
        config::CliOverrides {
            stream_bind_address: cli.stream_bind_address,
            stream_port: cli.stream_port,
            control_bind_address: cli.control_bind_address,
            control_port: cli.control_port,
            http_bind_address: cli.http_bind_address,
            http_port: cli.http_port,
            doc_root: cli.doc_root,
            buffer: cli.buffer,
            codec: cli.codec,
            sampleformat: cli.sampleformat,
            sources: cli.sources,
            auth_enabled: cli.auth,
            auth_secret: cli.auth_secret,
            #[cfg(feature = "encryption")]
            encryption_psk: cli.encryption_psk,
            #[cfg(feature = "mdns")]
            no_mdns: cli.mdns_disable,
            #[cfg(feature = "mdns")]
            mdns_name: cli.mdns_name,
        },
    );

    // Validate auth before doing anything else: refuse to start an enabled-but-
    // secretless config that would otherwise sign tokens with an empty key.
    server_config.auth.validate()?;
    if server_config.auth.enabled {
        tracing::info!("Control API authentication: ENABLED");
    } else {
        tracing::warn!(
            "Control API authentication: DISABLED — anyone who can reach the \
             control/HTTP/WebSocket ports has full control of the server"
        );
    }

    let codec = server_config.server.codec.clone();
    let sample_format_str = server_config.server.sample_format.clone();
    let default_format: snapcast_proto::SampleFormat = sample_format_str.parse().map_err(|e| {
        anyhow::anyhow!("invalid default sampleformat '{}': {e}", sample_format_str)
    })?;

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (mut server, mut events) = SnapServer::new(server_config.server);

        // Set up streams from configured sources
        for source in &server_config.sources {
            let parsed = match stream::uri::StreamUri::parse(source) {
                Ok(p) => p,
                Err(e) => {
                    tracing::error!(source, error = %e, "Skipping malformed stream URI");
                    continue;
                }
            };
            let name = parsed.param("name").unwrap_or("default").to_string();
            let format = match parsed.param("sampleformat") {
                Some(sampleformat) => match sampleformat.parse() {
                    Ok(format) => format,
                    Err(e) => {
                        tracing::error!(
                            source,
                            sampleformat,
                            error = %e,
                            "Skipping stream with invalid sampleformat"
                        );
                        continue;
                    }
                },
                None => default_format,
            };

            let tx = server.add_stream(&name);

            let chunk_frames = match compute_stream_chunk_frames(&codec, format) {
                Ok(frames) => frames,
                Err(e) => {
                    tracing::error!(
                        source,
                        sample_rate = format.rate(),
                        codec = codec,
                        error = %e,
                        "Skipping stream with invalid chunk-frame configuration"
                    );
                    continue;
                }
            };

            // Start stream reader
            let reader_handle = match parsed.scheme.as_str() {
                "pipe" => stream::pipe::start(parsed, format, chunk_frames, tx),
                "file" => stream::file::start(parsed, format, chunk_frames, tx),
                "process" => stream::process::start(parsed, format, chunk_frames, tx),
                "tcp" => stream::tcp::start(parsed, format, chunk_frames, tx),
                "librespot" => {
                    let (meta_tx, meta_rx) = tokio::sync::mpsc::channel(32);
                    spawn_stream_metadata_bridge(name.clone(), meta_rx, server.command_sender());
                    stream::librespot::start(parsed, format, tx, meta_tx)
                }
                "airplay" => {
                    let (meta_tx, meta_rx) = tokio::sync::mpsc::channel(32);
                    spawn_stream_metadata_bridge(name.clone(), meta_rx, server.command_sender());
                    stream::airplay::start(parsed, format, tx, meta_tx)
                }
                other => {
                    tracing::error!(scheme = other, "Unsupported stream scheme");
                    continue;
                }
            };

            if let Err(e) = reader_handle {
                tracing::error!(source, error = %e, "Failed to start stream reader");
            }
        }

        // mDNS advertisement (held alive for the lifetime of the server)
        #[cfg(feature = "mdns")]
        let _mdns = if !mdns_disable {
            let name = mdns_name
                .as_deref()
                .unwrap_or(snapcast_proto::DEFAULT_SERVER_NAME);
            let regtype = snapcast_proto::DEFAULT_MDNS_SERVICE_TYPE
                .trim_end_matches("local.")
                .trim_end_matches('.');
            match astro_dnssd::DNSServiceBuilder::new(regtype, server_config.stream_port)
                .with_name(name)
                .register()
            {
                Ok(svc) => {
                    tracing::info!(
                        port = server_config.stream_port,
                        service_type = regtype,
                        name,
                        "mDNS: advertising"
                    );
                    Some(svc)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "mDNS advertisement failed");
                    None
                }
            }
        } else {
            None
        };

        // JSON-RPC control servers
        let (notify_tx, _) = tokio::sync::broadcast::channel::<serde_json::Value>(256);
        let auth_cfg = std::sync::Arc::new(server_config.auth.clone());
        let methods = std::sync::Arc::new(std::collections::HashSet::<String>::new());
        let notifications = std::sync::Arc::new(std::collections::HashSet::<String>::new());

        // Event channel for control servers (separate from library events)
        let (ctrl_event_tx, mut ctrl_event_rx) = tokio::sync::mpsc::channel::<ControlEvent>(256);

        // TCP JSON-RPC control
        let control_cfg = control::ControlConfig {
            bind_address: server_config.control_bind_address.clone(),
            port: server_config.control_port,
            event_tx: ctrl_event_tx.clone(),
            notify_tx: notify_tx.clone(),
            auth_config: std::sync::Arc::clone(&auth_cfg),
            cmd_tx: server.command_sender(),
            registered_methods: std::sync::Arc::clone(&methods),
            registered_notifications: std::sync::Arc::clone(&notifications),
        };
        tokio::spawn(async move {
            if let Err(e) = control::run_tcp(control_cfg).await {
                tracing::error!(error = %e, "Control server error");
            }
        });

        // HTTP/WebSocket + Snapweb
        let http_cfg = http::HttpConfig {
            bind_address: server_config.http_bind_address.clone(),
            port: server_config.http_port,
            doc_root: server_config.doc_root.clone(),
            event_tx: ctrl_event_tx.clone(),
            notify_tx: notify_tx.clone(),
            auth_config: std::sync::Arc::clone(&auth_cfg),
            cmd_tx: server.command_sender(),
        };
        tokio::spawn(async move {
            if let Err(e) = http::run_http(http_cfg).await {
                tracing::error!(error = %e, "HTTP server error");
            }
        });

        // Drain control events (JSON-RPC extension point)
        tokio::spawn(async move {
            while let Some(event) = ctrl_event_rx.recv().await {
                match event {
                    ControlEvent::JsonRpc {
                        client_id,
                        request,
                        response_tx,
                    } => {
                        tracing::debug!(client_id, ?request, "Unhandled JSON-RPC");
                        drop(response_tx); // explicitly drop — handler will see channel closed
                    }
                }
            }
        });

        // Broadcast server events as JSON-RPC notifications
        let event_notify_tx = notify_tx.clone();
        let event_cmd_tx = server.command_sender();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let notification: Option<serde_json::Value> = match event {
                    ServerEvent::ClientConnected { id, .. } => {
                        let client_json = get_client_from_status(&event_cmd_tx, &id).await;
                        Some(notify::client_on_connect(
                            &id,
                            client_payload_for_notification(&id, client_json),
                        ))
                    }
                    ServerEvent::ClientDisconnected { id } => {
                        let client_json = get_client_from_status(&event_cmd_tx, &id).await;
                        Some(notify::client_on_disconnect(
                            &id,
                            client_payload_for_notification(&id, client_json),
                        ))
                    }
                    ServerEvent::ClientVolumeChanged {
                        client_id,
                        volume,
                        muted,
                    } => Some(notify::client_on_volume_changed(&client_id, volume, muted)),
                    ServerEvent::ClientLatencyChanged { client_id, latency } => {
                        Some(notify::client_on_latency_changed(&client_id, latency))
                    }
                    ServerEvent::ClientNameChanged { client_id, name } => {
                        Some(notify::client_on_name_changed(&client_id, &name))
                    }
                    ServerEvent::GroupStreamChanged {
                        group_id,
                        stream_id,
                    } => Some(notify::group_on_stream_changed(&group_id, &stream_id)),
                    ServerEvent::GroupMuteChanged { group_id, muted } => {
                        Some(notify::group_on_mute(&group_id, muted))
                    }
                    ServerEvent::GroupNameChanged { group_id, name } => {
                        Some(notify::group_on_name_changed(&group_id, &name))
                    }
                    ServerEvent::StreamStatus { stream_id, status } => {
                        tracing::info!(stream_id, status, "Stream status");
                        // Fetch full stream object for the notification
                        let full_status =
                            status_payload_for_notification(get_full_status(&event_cmd_tx).await);
                        let stream_json = full_status["server"]["streams"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|s| s["id"].as_str() == Some(&stream_id))
                            .cloned()
                            .unwrap_or_default();
                        Some(notify::stream_on_update(&stream_id, stream_json))
                    }
                    ServerEvent::StreamMetaChanged {
                        stream_id,
                        metadata,
                    } => {
                        let properties = metadata_pairs_to_value(metadata);
                        Some(notify::stream_on_properties(&stream_id, properties))
                    }
                    ServerEvent::ServerUpdated => {
                        let status =
                            status_payload_for_notification(get_full_status(&event_cmd_tx).await);
                        Some(notify::server_on_update(status))
                    }
                    _ => None,
                };
                if let Some(n) = notification {
                    let _ = event_notify_tx.send(n);
                }
            }
        });

        // The library owns no port; the binary binds the audio listener and
        // hands it to serve().
        let listener = tokio::net::TcpListener::bind((
            server_config.stream_bind_address.as_str(),
            server_config.stream_port,
        ))
        .await?;

        let cmd = server.command_sender();
        let mut serve_task = tokio::spawn(async move { server.serve(listener).await });
        tokio::select! {
            serve_result = &mut serve_task => {
                serve_result.map_err(|e| anyhow::anyhow!("server task join failed: {e}"))?
            }
            signal_result = tokio::signal::ctrl_c() => {
                signal_result.map_err(|e| anyhow::anyhow!("failed to listen for Ctrl-C: {e}"))?;
                tracing::info!("Received Ctrl-C, shutting down");
                if cmd.send(ServerCommand::Stop).await.is_err() {
                    tracing::warn!("failed to send stop command: server command channel closed");
                }
                match tokio::time::timeout(std::time::Duration::from_secs(2), serve_task).await {
                    Ok(serve_result) => {
                        serve_result.map_err(|e| anyhow::anyhow!("server task join failed: {e}"))?
                    }
                    Err(_) => anyhow::bail!("timeout waiting for graceful shutdown"),
                }
            }
        }
    })
}

/// Fetch full server status as JSON via GetStatus command.
async fn get_full_status(cmd_tx: &tokio::sync::mpsc::Sender<ServerCommand>) -> serde_json::Value {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if cmd_tx
        .send(ServerCommand::GetStatus { response_tx: tx })
        .await
        .is_ok()
        && let Ok(status) = rx.await
    {
        return serde_json::to_value(status).unwrap_or_default();
    }
    serde_json::Value::Null
}

fn status_payload_for_notification(status: serde_json::Value) -> serde_json::Value {
    if status.is_object() {
        status
    } else {
        serde_json::json!({})
    }
}

fn client_payload_for_notification(
    client_id: &str,
    client: serde_json::Value,
) -> serde_json::Value {
    if client.is_object() {
        client
    } else {
        serde_json::json!({ "id": client_id })
    }
}

fn metadata_pairs_to_value(metadata: HashMap<String, serde_json::Value>) -> serde_json::Value {
    serde_json::Value::Object(metadata.into_iter().collect())
}

fn spawn_stream_metadata_bridge(
    stream_id: String,
    mut meta_rx: tokio::sync::mpsc::Receiver<(String, String)>,
    cmd_tx: tokio::sync::mpsc::Sender<ServerCommand>,
) {
    tokio::spawn(async move {
        let mut properties: HashMap<String, serde_json::Value> = HashMap::new();
        while let Some((key, value)) = meta_rx.recv().await {
            properties.insert(key, serde_json::Value::String(value));
            if cmd_tx
                .send(ServerCommand::SetStreamMeta {
                    stream_id: stream_id.clone(),
                    metadata: properties.clone(),
                })
                .await
                .is_err()
            {
                tracing::warn!(
                    stream_id,
                    "failed to forward stream metadata: server command channel closed"
                );
                break;
            }
        }
    });
}

/// Find a client in the current status by ID.
async fn get_client_from_status(
    cmd_tx: &tokio::sync::mpsc::Sender<ServerCommand>,
    client_id: &str,
) -> serde_json::Value {
    let status = get_full_status(cmd_tx).await;
    status["server"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["clients"].as_array().into_iter().flatten())
        .find(|c| c["id"].as_str() == Some(client_id))
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_output_reports_compile_time_options_consistently() {
        let version = version_with_compile_options();
        let options = compile_time_options();
        assert!(version.starts_with(env!("CARGO_PKG_VERSION")));
        if options.is_empty() {
            assert_eq!(version, env!("CARGO_PKG_VERSION"));
        } else {
            assert!(version.contains("compile-time options: "));
            for option in options {
                assert!(version.contains(option), "{version}");
            }
        }
    }

    #[test]
    fn status_payload_falls_back_to_empty_object() {
        assert_eq!(
            status_payload_for_notification(serde_json::Value::Null),
            serde_json::json!({})
        );
        assert_eq!(
            status_payload_for_notification(serde_json::json!({"server":{"groups":[]}})),
            serde_json::json!({"server":{"groups":[]}})
        );
    }

    #[test]
    fn client_payload_falls_back_to_minimal_object() {
        assert_eq!(
            client_payload_for_notification("c1", serde_json::Value::Null),
            serde_json::json!({"id":"c1"})
        );
        assert_eq!(
            client_payload_for_notification("c1", serde_json::json!({"id":"c1","name":"Kitchen"})),
            serde_json::json!({"id":"c1","name":"Kitchen"})
        );
    }

    #[test]
    fn metadata_pairs_to_value_returns_object() {
        let mut metadata = HashMap::new();
        metadata.insert("artist".to_string(), serde_json::json!("Massive Attack"));
        metadata.insert("title".to_string(), serde_json::json!("Teardrop"));
        let value = metadata_pairs_to_value(metadata);
        assert!(value.is_object());
        assert_eq!(value["artist"], "Massive Attack");
        assert_eq!(value["title"], "Teardrop");
    }

    #[test]
    fn compute_stream_chunk_frames_returns_expected_values() {
        let flac_frames =
            compute_stream_chunk_frames("flac", snapcast_proto::SampleFormat::new(1, 16, 2))
                .expect("flac chunk frames");
        assert_eq!(flac_frames, 1152);

        let flac_rusty_frames = compute_stream_chunk_frames(
            CODEC_FLAC_RUSTY,
            snapcast_proto::SampleFormat::new(1, 16, 2),
        )
        .expect("flac-rusty chunk frames");
        assert_eq!(flac_rusty_frames, 1152);

        let pcm_frames =
            compute_stream_chunk_frames("pcm", snapcast_proto::SampleFormat::new(48_000, 16, 2))
                .expect("pcm chunk frames");
        assert_eq!(pcm_frames, 960);
    }

    #[test]
    fn compute_stream_chunk_frames_rejects_too_low_sample_rate() {
        let err = compute_stream_chunk_frames("pcm", snapcast_proto::SampleFormat::new(1, 16, 2))
            .unwrap_err();
        assert!(err.to_string().contains("too low"));
    }

    #[tokio::test]
    async fn stream_metadata_bridge_forwards_set_stream_meta_updates() {
        let (meta_tx, meta_rx) = tokio::sync::mpsc::channel::<(String, String)>(8);
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel::<ServerCommand>(8);
        spawn_stream_metadata_bridge("default".to_string(), meta_rx, cmd_tx);

        meta_tx
            .send(("artist".to_string(), "Massive Attack".to_string()))
            .await
            .expect("first metadata send");
        meta_tx
            .send(("title".to_string(), "Teardrop".to_string()))
            .await
            .expect("second metadata send");
        drop(meta_tx);

        let first = tokio::time::timeout(std::time::Duration::from_millis(200), cmd_rx.recv())
            .await
            .expect("first command timeout")
            .expect("first command present");
        match first {
            ServerCommand::SetStreamMeta {
                stream_id,
                metadata,
            } => {
                assert_eq!(stream_id, "default");
                assert_eq!(
                    metadata.get("artist"),
                    Some(&serde_json::json!("Massive Attack"))
                );
                assert_eq!(metadata.len(), 1);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let second = tokio::time::timeout(std::time::Duration::from_millis(200), cmd_rx.recv())
            .await
            .expect("second command timeout")
            .expect("second command present");
        match second {
            ServerCommand::SetStreamMeta {
                stream_id,
                metadata,
            } => {
                assert_eq!(stream_id, "default");
                assert_eq!(
                    metadata.get("artist"),
                    Some(&serde_json::json!("Massive Attack"))
                );
                assert_eq!(metadata.get("title"), Some(&serde_json::json!("Teardrop")));
                assert_eq!(metadata.len(), 2);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}

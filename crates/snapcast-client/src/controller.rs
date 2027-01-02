//! Controller — main orchestrator that wires connection, decoder, stream, and player.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use snapcast_proto::message::codec_header::CodecHeader;
use snapcast_proto::message::factory::{MessagePayload, TypedMessage};
use snapcast_proto::message::hello::{Auth, Hello};
use snapcast_proto::message::server_settings::ServerSettings;
use snapcast_proto::message::time::Time;
use snapcast_proto::{MessageType, SampleFormat};
use tokio::sync::mpsc;

use crate::connection::SnapConnection;
use crate::decoder::null::NullDecoder;
use crate::decoder::{self, Decoder, PcmDecoder};
use crate::stream::{PcmChunk, SampleEncoding, Stream};
use crate::time_provider::TimeProvider;
use crate::{ClientCommand, ClientEvent};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_RECONNECT_DELAY_SECS: u32 = 30;
const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
const SYNC_INTERVAL: Duration = Duration::from_secs(1);
const QUICK_SYNC_INTERVAL: Duration = Duration::from_millis(100);

/// Main orchestrator wiring connection, decoder, stream, and audio output.
pub struct Controller {
    settings: crate::ClientConfig,
    connection: SnapConnection,
    time_provider: Arc<Mutex<TimeProvider>>,
    stream: Option<Arc<Mutex<Stream>>>,
    decoder: Option<Box<dyn Decoder>>,
    sample_format: SampleFormat,
    sample_encoding: SampleEncoding,
    server_settings: Option<ServerSettings>,
    event_tx: mpsc::Sender<ClientEvent>,
    audio_tx: mpsc::Sender<crate::AudioFrame>,
    wirechunk_stats_last_log: Instant,
    wirechunk_stats_chunks: u64,
    wirechunk_stats_payload_bytes: u64,
    wirechunk_stats_decoded_bytes: u64,
}

impl Controller {
    /// Create a new controller with the given settings and event channels.
    pub fn new(
        settings: crate::ClientConfig,
        event_tx: mpsc::Sender<ClientEvent>,
        audio_tx: mpsc::Sender<crate::AudioFrame>,
        time_provider: Arc<Mutex<TimeProvider>>,
        stream: Arc<Mutex<Stream>>,
    ) -> Result<Self> {
        let connection = SnapConnection::new(
            &settings.scheme,
            &settings.host,
            settings.port,
            #[cfg(feature = "tls")]
            crate::connection::wss::WssConfig {
                server_certificate: settings.server_certificate.clone(),
                certificate: settings.certificate.clone(),
                certificate_key: settings.certificate_key.clone(),
                key_password: settings.key_password.clone(),
            },
        )?;

        Ok(Self {
            connection,
            settings,
            time_provider,
            stream: Some(stream),
            decoder: None,
            sample_format: SampleFormat::default(),
            sample_encoding: SampleEncoding::PcmInt,
            server_settings: None,
            event_tx,
            audio_tx,
            wirechunk_stats_last_log: Instant::now(),
            wirechunk_stats_chunks: 0,
            wirechunk_stats_payload_bytes: 0,
            wirechunk_stats_decoded_bytes: 0,
        })
    }

    /// Run the client, reconnecting on errors until stopped.
    pub async fn run(&mut self, mut command_rx: mpsc::Receiver<ClientCommand>) -> Result<()> {
        if self.settings.host.is_empty() {
            bail!("No server host configured — specify a server address");
        }

        let mut attempts = 0u32;
        let mut deferred = VecDeque::new();
        loop {
            let startup = tokio::select! {
                () = Self::wait_for_stop(&mut command_rx, &mut deferred) => {
                    self.cleanup();
                    return Ok(());
                }
                result = self.connect_and_handshake() => result,
            };
            let result = match startup {
                Ok(()) => self.receive_loop(&mut command_rx, &mut deferred).await,
                Err(err) => Err(err),
            };
            match result {
                Ok(()) => {
                    self.cleanup();
                    return Ok(());
                }
                Err(e) => {
                    if attempts == 0 {
                        tracing::warn!("Connection failed: {e}");
                    } else {
                        tracing::debug!("Reconnect attempt {attempts} failed: {e}");
                    }
                    self.emit(ClientEvent::Disconnected {
                        reason: e.to_string(),
                    });
                    attempts = attempts.saturating_add(1);
                }
            }
            self.cleanup();
            let delay = Duration::from_secs(attempts.min(MAX_RECONNECT_DELAY_SECS) as u64);
            tokio::select! {
                () = Self::wait_for_stop(&mut command_rx, &mut deferred) => return Ok(()),
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    async fn connect_and_handshake(&mut self) -> Result<()> {
        self.connection.connect().await?;
        tracing::info!(
            scheme = %self.settings.scheme,
            host = %self.settings.host,
            port = self.settings.port,
            "Connected"
        );
        self.emit(ClientEvent::Connected {
            host: self.settings.host.clone(),
            port: self.settings.port,
        });

        self.send_hello().await
    }

    async fn send_hello(&mut self) -> Result<()> {
        let mac = get_mac_address();
        let id = if self.settings.host_id.is_empty() {
            mac.clone()
        } else {
            self.settings.host_id.clone()
        };

        let auth = self.settings.auth.as_ref().map(|a| Auth {
            scheme: a.scheme.clone(),
            param: a.param.clone(),
        });

        let hello = Hello {
            mac,
            host_name: hostname(),
            version: VERSION.to_string(),
            client_name: self.settings.client_name.clone(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            instance: self.settings.instance,
            id,
            snap_stream_protocol_version: snapcast_proto::PROTOCOL_VERSION,
            auth,
        };

        #[cfg(not(any(feature = "websocket", feature = "tls")))]
        {
            let SnapConnection::Tcp(connection) = &mut self.connection;
            match connection
                .send_request(
                    MessageType::Hello,
                    &MessagePayload::Hello(hello),
                    HELLO_TIMEOUT,
                )
                .await
            {
                Ok(response) => return self.handle_hello_request_response(response),
                Err(error) if is_request_timeout(&error) => {
                    tracing::warn!(
                        "Hello request timed out waiting for refers_to response; trying legacy handshake fallback"
                    );
                    // TODO: Remove this fallback once all supported snapserver versions
                    // always correlate ServerSettings to Hello via refers_to.
                    return self
                        .wait_for_hello_handshake_messages()
                        .await
                        .with_context(|| {
                            format!(
                                "waiting for server handshake message timed out after {}s",
                                HELLO_TIMEOUT.as_secs()
                            )
                        });
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "waiting for server handshake response timed out after {}s",
                            HELLO_TIMEOUT.as_secs()
                        )
                    });
                }
            }
        }

        #[cfg(any(feature = "websocket", feature = "tls"))]
        if let SnapConnection::Tcp(connection) = &mut self.connection {
            match connection
                .send_request(
                    MessageType::Hello,
                    &MessagePayload::Hello(hello),
                    HELLO_TIMEOUT,
                )
                .await
            {
                Ok(response) => return self.handle_hello_request_response(response),
                Err(error) if is_request_timeout(&error) => {
                    tracing::warn!(
                        "Hello request timed out waiting for refers_to response; trying legacy handshake fallback"
                    );
                    // TODO: Remove this fallback once all supported snapserver versions
                    // always correlate ServerSettings to Hello via refers_to.
                    return self
                        .wait_for_hello_handshake_messages()
                        .await
                        .with_context(|| {
                            format!(
                                "waiting for server handshake message timed out after {}s",
                                HELLO_TIMEOUT.as_secs()
                            )
                        });
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "waiting for server handshake response timed out after {}s",
                            HELLO_TIMEOUT.as_secs()
                        )
                    });
                }
            }
        }

        #[cfg(any(feature = "websocket", feature = "tls"))]
        {
            self.connection
                .send(MessageType::Hello, &MessagePayload::Hello(hello))
                .await?;

            return self
                .wait_for_hello_handshake_messages()
                .await
                .with_context(|| {
                    format!(
                        "waiting for server handshake message timed out after {}s",
                        HELLO_TIMEOUT.as_secs()
                    )
                });
        }
    }

    fn handle_hello_request_response(&mut self, response: TypedMessage) -> Result<()> {
        match response.payload {
            MessagePayload::ServerSettings(ss) => {
                self.emit(ClientEvent::ServerSettings {
                    buffer_ms: ss.buffer_ms,
                    latency: ss.latency,
                    volume: ss.volume,
                    muted: ss.muted,
                });
                self.apply_server_settings(&ss);
                self.server_settings = Some(ss);
                Ok(())
            }
            MessagePayload::Error(e) => {
                bail!("Server rejected Hello: {} (code {})", e.error, e.code)
            }
            _ => bail!(
                "received unexpected message type as response to hello request: {:?}",
                response.base.msg_type
            ),
        }
    }

    async fn receive_loop(
        &mut self,
        command_rx: &mut mpsc::Receiver<ClientCommand>,
        deferred: &mut VecDeque<ClientCommand>,
    ) -> Result<()> {
        let mut sync_timer = tokio::time::interval(SYNC_INTERVAL);
        const INITIAL_QUICK_SYNCS: u32 = 50;
        let mut quick_syncs_remaining = INITIAL_QUICK_SYNCS;
        let mut quick_sync_timer = tokio::time::interval(QUICK_SYNC_INTERVAL);
        let mut received_time = false;
        let mut sync_complete = false;

        self.connection
            .send(MessageType::Time, &MessagePayload::Time(Time::new()))
            .await
            .ok();

        loop {
            tokio::select! {
                msg = self.connection.recv() => {
                    let msg = msg?;
                    received_time |= matches!(&msg.payload, MessagePayload::Time(_));
                    self.handle_message(msg)?;
                }
                cmd = async {
                    match deferred.pop_front() {
                        Some(cmd) => Some(cmd),
                        None => command_rx.recv().await,
                    }
                } => {
                    match cmd {
                        Some(ClientCommand::Stop) | None => {
                            tracing::info!("Stop command received");
                            return Ok(());
                        }
                        Some(ClientCommand::SetVolume { volume, muted }) => {
                            tracing::debug!(volume, muted, "Sending volume change to server");
                            self.connection
                                .send(
                                    MessageType::ClientInfo,
                                    &MessagePayload::ClientInfo(
                                        snapcast_proto::message::client_info::ClientInfo {
                                            volume,
                                            muted,
                                        },
                                    ),
                                )
                                .await?;
                        }
                        #[cfg(feature = "custom-protocol")]
                        Some(ClientCommand::SendCustom(msg)) => {
                            self.connection
                                .send(
                                    MessageType::Custom(msg.type_id),
                                    &MessagePayload::Custom(msg.payload),
                                )
                                .await?;
                        }
                    }
                }
                _ = quick_sync_timer.tick(), if quick_syncs_remaining > 0 => {
                    quick_syncs_remaining -= 1;
                    self.connection
                        .send(MessageType::Time, &MessagePayload::Time(Time::new()))
                        .await
                        .ok();
                }
                _ = sync_timer.tick(), if quick_syncs_remaining == 0 => {
                    self.connection
                        .send(MessageType::Time, &MessagePayload::Time(Time::new()))
                        .await
                        .ok();
                }
            }
            if !sync_complete && quick_syncs_remaining == 0 && received_time {
                let diff = self
                    .time_provider
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .diff_to_server_usec();
                let diff_ms = diff as f64 / 1000.0;
                tracing::info!(monotonic_offset_ms = diff_ms, "Time sync complete");
                self.emit(ClientEvent::TimeSyncComplete { diff_ms });
                sync_complete = true;
            }
        }
    }

    async fn wait_for_stop(
        command_rx: &mut mpsc::Receiver<ClientCommand>,
        deferred: &mut VecDeque<ClientCommand>,
    ) {
        while let Some(command) = command_rx.recv().await {
            if matches!(command, ClientCommand::Stop) {
                tracing::info!("Stop command received");
                return;
            }
            // Keep draining so a Stop behind other commands can always be reached.
            if deferred.len() < command_rx.max_capacity() {
                deferred.push_back(command);
            } else {
                tracing::warn!("dropping client command: offline command backlog is full");
            }
        }
    }

    fn handle_message(&mut self, msg: TypedMessage) -> Result<()> {
        match msg.payload {
            MessagePayload::WireChunk(wc) => {
                if let Some(ref mut dec) = self.decoder {
                    let payload_bytes = wc.payload.len();
                    let mut data = wc.payload;
                    if dec.decode(&mut data)? {
                        let decoded_bytes = data.len();
                        let mut audio_permit = match self.audio_tx.try_reserve() {
                            Ok(permit) => Some(permit),
                            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                tracing::warn!(
                                    "dropping decoded audio frame: audio channel is full"
                                );
                                None
                            }
                            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                tracing::warn!(
                                    "dropping decoded audio frame: audio channel is closed"
                                );
                                None
                            }
                        };

                        let samples_for_audio_tx = if audio_permit.is_some() {
                            Some(samples_to_f32(
                                &data,
                                self.sample_format,
                                self.sample_encoding,
                            )?)
                        } else {
                            None
                        };

                        let chunk = PcmChunk::new_with_encoding(
                            wc.timestamp,
                            data,
                            self.sample_format,
                            self.sample_encoding,
                        );
                        if let Some(ref stream) = self.stream {
                            stream
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .add_chunk(chunk);
                        }

                        if let Some(samples) = samples_for_audio_tx.filter(|s| !s.is_empty()) {
                            if let Some(permit) = audio_permit.take() {
                                permit.send(crate::AudioFrame {
                                    samples,
                                    sample_rate: self.sample_format.rate(),
                                    channels: self.sample_format.channels(),
                                    timestamp_usec: wc.timestamp.sec as i64 * 1_000_000
                                        + wc.timestamp.usec as i64,
                                });
                            }
                        }
                        drop(audio_permit);
                        self.log_wirechunk_stats(payload_bytes, decoded_bytes);
                    }
                }
            }
            MessagePayload::ServerSettings(ss) => {
                self.emit(ClientEvent::ServerSettings {
                    buffer_ms: ss.buffer_ms,
                    latency: ss.latency,
                    volume: ss.volume,
                    muted: ss.muted,
                });
                self.emit(ClientEvent::VolumeChanged {
                    volume: ss.volume,
                    muted: ss.muted,
                });
                self.apply_server_settings(&ss);
                self.server_settings = Some(ss);
            }
            MessagePayload::CodecHeader(ch) => {
                self.init_audio_pipeline(&ch)?;
            }
            MessagePayload::Time(t) => {
                let s2c = msg.base.received - msg.base.sent;
                self.time_provider
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_diff(&t.latency, &s2c);
            }
            MessagePayload::Error(e) => {
                tracing::error!(code = e.code, error = %e.error, "Server error");
            }
            #[cfg(feature = "custom-protocol")]
            MessagePayload::Custom(payload) => {
                if let MessageType::Custom(type_id) = msg.base.msg_type {
                    self.emit(ClientEvent::CustomMessage(
                        snapcast_proto::CustomMessage::new(type_id, payload),
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn apply_server_settings(&mut self, ss: &ServerSettings) {
        if let Some(ref stream) = self.stream {
            let buf_ms = (ss.buffer_ms - ss.latency - self.settings.latency).max(0);
            stream
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_buffer_ms(buf_ms as i64);
        }
    }

    #[cfg(any(feature = "websocket", feature = "tls"))]
    async fn wait_for_hello_handshake_messages(&mut self) -> Result<()> {
        loop {
            let response = self.recv_timeout(HELLO_TIMEOUT).await?;
            match response.payload {
                MessagePayload::ServerSettings(ss) => {
                    self.emit(ClientEvent::ServerSettings {
                        buffer_ms: ss.buffer_ms,
                        latency: ss.latency,
                        volume: ss.volume,
                        muted: ss.muted,
                    });
                    self.apply_server_settings(&ss);
                    self.server_settings = Some(ss);
                    return Ok(());
                }
                MessagePayload::CodecHeader(ch) => {
                    self.init_audio_pipeline(&ch)?;
                }
                MessagePayload::Error(e) => {
                    bail!("Server rejected Hello: {} (code {})", e.error, e.code)
                }
                _ => tracing::debug!(
                    "Ignoring message during handshake: {:?}",
                    response.base.msg_type
                ),
            }
        }
    }

    #[cfg(not(any(feature = "websocket", feature = "tls")))]
    async fn wait_for_hello_handshake_messages(&mut self) -> Result<()> {
        loop {
            let response = self.connection.recv().await?;
            match response.payload {
                MessagePayload::ServerSettings(ss) => {
                    self.emit(ClientEvent::ServerSettings {
                        buffer_ms: ss.buffer_ms,
                        latency: ss.latency,
                        volume: ss.volume,
                        muted: ss.muted,
                    });
                    self.apply_server_settings(&ss);
                    self.server_settings = Some(ss);
                    return Ok(());
                }
                MessagePayload::CodecHeader(ch) => {
                    self.init_audio_pipeline(&ch)?;
                }
                MessagePayload::Error(e) => {
                    bail!("Server rejected Hello: {} (code {})", e.error, e.code)
                }
                _ => tracing::debug!(
                    "Ignoring message during handshake: {:?}",
                    response.base.msg_type
                ),
            }
        }
    }

    fn init_audio_pipeline(&mut self, header: &CodecHeader) -> Result<()> {
        let mut dec: Box<dyn Decoder> = match header.codec.as_str() {
            "pcm" => Box::new(PcmDecoder::new()),
            "null" => Box::new(NullDecoder::new()),
            "flac" => {
                #[cfg(feature = "flac-rusty-decode")]
                {
                    Box::new(decoder::flac::create_rusty(header)?)
                }
                #[cfg(not(feature = "flac-rusty-decode"))]
                {
                    Box::new(decoder::flac::create(header)?)
                }
            }
            "ogg" => Box::new(decoder::vorbis::create(header)?),
            "opus" => Box::new(decoder::opus::create(header)?),
            #[cfg(all(feature = "f32lz4", feature = "encryption"))]
            "f32lz4" => Box::new(decoder::f32lz4::create(
                self.settings.encryption_psk.as_deref(),
            )),
            #[cfg(all(feature = "f32lz4", not(feature = "encryption")))]
            "f32lz4" => Box::new(decoder::f32lz4::create()),
            other => bail!("unsupported codec: {other}"),
        };

        self.sample_format = dec.set_header(header)?;
        self.sample_encoding = dec.output_encoding();
        tracing::info!(codec = %header.codec, format = %self.sample_format, "Codec initialized");

        self.emit(ClientEvent::StreamStarted {
            codec: header.codec.clone(),
            format: self.sample_format,
        });

        // Reinitialize the shared stream (binary's player holds the same Arc)
        if let Some(ref stream) = self.stream {
            let mut s = stream.lock().unwrap_or_else(|e| e.into_inner());
            *s = Stream::with_encoding(self.sample_format, self.sample_encoding);
            if let Some(ref ss) = self.server_settings {
                let buf_ms = (ss.buffer_ms - ss.latency - self.settings.latency).max(0);
                s.set_buffer_ms(buf_ms as i64);
            }
        }

        self.decoder = Some(dec);
        Ok(())
    }

    #[cfg(any(feature = "websocket", feature = "tls"))]
    async fn recv_timeout(&mut self, timeout: Duration) -> Result<TypedMessage> {
        tokio::time::timeout(timeout, self.connection.recv())
            .await
            .map_err(|_| anyhow::anyhow!("receive timed out"))?
    }

    fn cleanup(&mut self) {
        // Don't clear self.stream — it's shared with the binary's player
        self.decoder = None;
        self.server_settings = None;
        self.time_provider
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset();
        self.connection.disconnect();
    }

    fn emit(&self, event: ClientEvent) {
        if let Err(e) = self.event_tx.try_send(event) {
            tracing::warn!(error = %e, "dropping client event");
        }
    }

    fn log_wirechunk_stats(&mut self, payload_bytes: usize, decoded_bytes: usize) {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }

        self.wirechunk_stats_chunks = self.wirechunk_stats_chunks.saturating_add(1);
        self.wirechunk_stats_payload_bytes = self
            .wirechunk_stats_payload_bytes
            .saturating_add(payload_bytes as u64);
        self.wirechunk_stats_decoded_bytes = self
            .wirechunk_stats_decoded_bytes
            .saturating_add(decoded_bytes as u64);

        if self.wirechunk_stats_last_log.elapsed() < Duration::from_secs(1) {
            return;
        }

        tracing::debug!(
            chunks = self.wirechunk_stats_chunks,
            payload_bytes = self.wirechunk_stats_payload_bytes,
            decoded_bytes = self.wirechunk_stats_decoded_bytes,
            "WireChunk hot-path stats (1s)"
        );
        self.wirechunk_stats_last_log = Instant::now();
        self.wirechunk_stats_chunks = 0;
        self.wirechunk_stats_payload_bytes = 0;
        self.wirechunk_stats_decoded_bytes = 0;
    }
}

fn hostname() -> String {
    hostname::get()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "unknown".to_string())
}

fn get_mac_address() -> String {
    mac_address::get_mac_address()
        .ok()
        .flatten()
        .map(|mac| mac.to_string().to_lowercase())
        .unwrap_or_else(|| "00:00:00:00:00:00".to_string())
}

fn is_request_timeout(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string().contains("request timed out"))
}

fn samples_to_f32(data: &[u8], format: SampleFormat, encoding: SampleEncoding) -> Result<Vec<f32>> {
    let samples = match encoding {
        SampleEncoding::Float32 => {
            let mut out = vec![0.0_f32; data.len() / 4];
            for (chunk, sample) in data.as_chunks::<4>().0.iter().zip(out.iter_mut()) {
                *sample = f32::from_le_bytes(*chunk);
            }
            out
        }
        SampleEncoding::PcmInt => match format.bits() {
            16 => {
                let mut out = vec![0.0_f32; data.len() / 2];
                for (chunk, sample) in data.as_chunks::<2>().0.iter().zip(out.iter_mut()) {
                    *sample = i16::from_le_bytes(*chunk) as f32 / i16::MAX as f32;
                }
                out
            }
            24 => {
                let mut out = vec![0.0_f32; data.len() / 4];
                for (chunk, sample) in data.as_chunks::<4>().0.iter().zip(out.iter_mut()) {
                    let sign = if (chunk[2] & 0x80) != 0 { 0xFF } else { 0x00 };
                    *sample = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], sign]) as f32
                        / snapcast_proto::PCM_24BIT_MAX;
                }
                out
            }
            32 => {
                let mut out = vec![0.0_f32; data.len() / 4];
                for (chunk, sample) in data.as_chunks::<4>().0.iter().zip(out.iter_mut()) {
                    *sample = i32::from_le_bytes(*chunk) as f32 / i32::MAX as f32;
                }
                out
            }
            _ => bail!(
                "unsupported PCM bit depth for sample conversion: {}",
                format.bits()
            ),
        },
    };
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual release-mode benchmark"]
    fn benchmark_conversion() {
        use std::hint::black_box;
        for (bits, encoding) in [
            (16, SampleEncoding::PcmInt),
            (24, SampleEncoding::PcmInt),
            (32, SampleEncoding::PcmInt),
            (32, SampleEncoding::Float32),
        ] {
            let data: Vec<u8> = (0..1920_i32)
                .flat_map(|i| {
                    let sample = i * 7919 - 7_000_000;
                    if bits == 16 {
                        (sample as i16).to_le_bytes().to_vec()
                    } else if encoding == SampleEncoding::Float32 {
                        (sample as f32 / 8_000_000.0).to_le_bytes().to_vec()
                    } else {
                        sample.to_le_bytes().to_vec()
                    }
                })
                .collect();
            let format = SampleFormat::new(48_000, bits, 2);
            assert_eq!(samples_to_f32(&data, format, encoding).unwrap().len(), 1920);
            crate::bench_support::measure(
                &format!("conversion/{bits}/{encoding:?}"),
                10_000,
                || {
                    black_box(samples_to_f32(black_box(&data), format, encoding).unwrap());
                },
            );
        }
    }
    use snapcast_proto::message::base::BaseMessage;
    use snapcast_proto::message::wire_chunk::WireChunk;
    use snapcast_proto::types::Timeval;

    /// Build a controller wired to in-memory channels (no network is touched until
    /// `connect()` is called, which these tests never do).
    fn make_controller() -> (
        Controller,
        mpsc::Receiver<ClientEvent>,
        mpsc::Receiver<crate::AudioFrame>,
        Arc<Mutex<Stream>>,
    ) {
        let (event_tx, event_rx) = mpsc::channel(64);
        let (audio_tx, audio_rx) = mpsc::channel(64);
        let time_provider = Arc::new(Mutex::new(TimeProvider::new()));
        let stream = Arc::new(Mutex::new(Stream::new(SampleFormat::new(48000, 16, 2))));
        let cfg = crate::ClientConfig {
            scheme: snapcast_proto::SCHEME_TCP.into(),
            host: "example.invalid".into(),
            ..Default::default()
        };
        let ctrl =
            Controller::new(cfg, event_tx, audio_tx, time_provider, Arc::clone(&stream)).unwrap();
        (ctrl, event_rx, audio_rx, stream)
    }

    fn base(msg_type: MessageType) -> BaseMessage {
        BaseMessage {
            msg_type,
            id: 0,
            refers_to: 0,
            sent: Timeval::default(),
            received: Timeval::default(),
            size: 0,
        }
    }

    fn drain_events(rx: &mut mpsc::Receiver<ClientEvent>) -> Vec<ClientEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    // ---- samples_to_f32 ----

    #[test]
    fn samples_to_f32_i16_normalizes_full_scale() {
        let f = SampleFormat::new(48000, 16, 2);
        let out = samples_to_f32(&i16::MAX.to_le_bytes(), f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out.len(), 1);
        assert!((out[0] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn samples_to_f32_float32_passthrough() {
        let f = SampleFormat::new(48000, 32, 2);
        let out = samples_to_f32(&0.5f32.to_le_bytes(), f, SampleEncoding::Float32).unwrap();
        assert_eq!(out, vec![0.5]);
    }

    #[test]
    fn samples_to_f32_24bit_zero() {
        let f = SampleFormat::new(48000, 24, 2);
        let out = samples_to_f32(&[0x00, 0x00, 0x00, 0x00], f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out, vec![0.0]);
    }

    #[test]
    fn samples_to_f32_24bit_sign_extends_correctly() {
        let f = SampleFormat::new(48000, 24, 2);
        let max = [0xFF, 0xFF, 0x7F, 0xAA];
        let min = [0x00, 0x00, 0x80, 0x55];
        let out_max = samples_to_f32(&max, f, SampleEncoding::PcmInt).unwrap();
        let out_min = samples_to_f32(&min, f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out_max.len(), 1);
        assert_eq!(out_min.len(), 1);
        assert!((out_max[0] - 1.0).abs() < 1e-6);
        assert!(out_min[0] <= -1.0);
    }

    #[test]
    fn samples_to_f32_i32_normalizes_full_scale() {
        let f = SampleFormat::new(48000, 32, 2);
        let out = samples_to_f32(&i32::MAX.to_le_bytes(), f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out.len(), 1);
        assert!((out[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn samples_to_f32_i16_min_is_negative_full_scale_or_lower() {
        let f = SampleFormat::new(48000, 16, 2);
        let out = samples_to_f32(&i16::MIN.to_le_bytes(), f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0] <= -1.0);
    }

    #[test]
    fn samples_to_f32_i32_min_is_negative_full_scale_or_lower() {
        let f = SampleFormat::new(48000, 32, 2);
        let out = samples_to_f32(&i32::MIN.to_le_bytes(), f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0] <= -1.0);
    }

    #[test]
    fn samples_to_f32_ignores_trailing_incomplete_sample_bytes() {
        let f = SampleFormat::new(48000, 16, 2);
        let bytes = [0x34, 0x12, 0xFF]; // one full i16 sample + one trailing byte
        let out = samples_to_f32(&bytes, f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out.len(), 1);
        assert!((out[0] - (0x1234i16 as f32 / i16::MAX as f32)).abs() < 1e-6);
    }

    #[test]
    fn samples_to_f32_24bit_ignores_trailing_incomplete_sample_bytes() {
        let f = SampleFormat::new(48000, 24, 2);
        let bytes = [0x01, 0x00, 0x00, 0xEE, 0xFF]; // one full padded sample + one trailing byte
        let out = samples_to_f32(&bytes, f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out.len(), 1);
        assert!((out[0] - (1.0 / snapcast_proto::PCM_24BIT_MAX)).abs() < 1e-9);
    }

    #[test]
    fn samples_to_f32_24bit_ignores_noisy_padded_byte() {
        let f = SampleFormat::new(48000, 24, 2);
        let clean = [0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x7F, 0x00];
        let noisy = [0x01, 0x00, 0x00, 0xEE, 0xFF, 0xFF, 0x7F, 0xCC];
        let out_clean = samples_to_f32(&clean, f, SampleEncoding::PcmInt).unwrap();
        let out_noisy = samples_to_f32(&noisy, f, SampleEncoding::PcmInt).unwrap();
        assert_eq!(out_clean, out_noisy);
    }

    #[test]
    fn samples_to_f32_unsupported_bit_depth_errors() {
        let f = SampleFormat::new(48000, 8, 2);
        assert!(samples_to_f32(&[1, 2, 3, 4], f, SampleEncoding::PcmInt).is_err());
    }

    // ---- handle_message branches ----

    #[test]
    fn handle_server_settings_emits_settings_and_volume() {
        let (mut ctrl, mut event_rx, _audio, _stream) = make_controller();
        let msg = TypedMessage {
            base: base(MessageType::ServerSettings),
            payload: MessagePayload::ServerSettings(ServerSettings {
                buffer_ms: 1000,
                latency: 0,
                volume: 60,
                muted: false,
            }),
        };
        ctrl.handle_message(msg).unwrap();
        let events = drain_events(&mut event_rx);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ClientEvent::ServerSettings { .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ClientEvent::VolumeChanged { volume: 60, .. }))
        );
    }

    #[test]
    fn apply_server_settings_clamps_negative_buffer_to_zero() {
        let (mut ctrl, _event_rx, _audio_rx, stream) = make_controller();
        ctrl.settings.latency = 400;
        ctrl.apply_server_settings(&ServerSettings {
            buffer_ms: 250,
            latency: 200,
            volume: 50,
            muted: false,
        });
        let current_buffer_ms = stream.lock().unwrap_or_else(|e| e.into_inner()).buffer_ms();
        assert_eq!(current_buffer_ms, 0);
    }

    #[test]
    fn handle_time_message_updates_provider_without_panic() {
        let (mut ctrl, _e, _a, _s) = make_controller();
        let mut b = base(MessageType::Time);
        b.sent = Timeval { sec: 1, usec: 0 };
        b.received = Timeval { sec: 1, usec: 500 };
        let msg = TypedMessage {
            base: b,
            payload: MessagePayload::Time(Time {
                latency: Timeval { sec: 0, usec: 200 },
            }),
        };
        ctrl.handle_message(msg).unwrap();
        let diff = ctrl
            .time_provider
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .diff_to_server_usec();
        assert_eq!(diff, -150);
    }

    #[test]
    fn handle_time_message_with_poisoned_time_provider_mutex_is_nonfatal() {
        let (event_tx, _event_rx) = mpsc::channel(8);
        let (audio_tx, _audio_rx) = mpsc::channel(8);
        let time_provider = Arc::new(Mutex::new(TimeProvider::new()));
        {
            let poisoned = Arc::clone(&time_provider);
            let _ = std::panic::catch_unwind(move || {
                let _guard = poisoned.lock().expect("lock poisoned mutex setup");
                panic!("poison mutex for test");
            });
        }
        let stream = Arc::new(Mutex::new(Stream::new(SampleFormat::new(48000, 16, 2))));
        let cfg = crate::ClientConfig {
            scheme: snapcast_proto::SCHEME_TCP.into(),
            host: "example.invalid".into(),
            ..Default::default()
        };
        let mut ctrl = Controller::new(cfg, event_tx, audio_tx, time_provider, stream).unwrap();

        let mut b = base(MessageType::Time);
        b.sent = Timeval { sec: 2, usec: 0 };
        b.received = Timeval { sec: 2, usec: 200 };
        let msg = TypedMessage {
            base: b,
            payload: MessagePayload::Time(Time {
                latency: Timeval { sec: 0, usec: 100 },
            }),
        };

        assert!(ctrl.handle_message(msg).is_ok());
    }

    #[test]
    fn handle_error_message_is_nonfatal() {
        let (mut ctrl, _e, _a, _s) = make_controller();
        let msg = TypedMessage {
            base: base(MessageType::Error),
            payload: MessagePayload::Error(snapcast_proto::message::error::Error {
                code: 500,
                error: "boom".into(),
                message: "server error".into(),
            }),
        };
        assert!(ctrl.handle_message(msg).is_ok());
    }

    #[test]
    fn handle_wirechunk_without_decoder_emits_no_audio() {
        let (mut ctrl, _e, mut audio_rx, _s) = make_controller();
        let msg = TypedMessage {
            base: base(MessageType::WireChunk),
            payload: MessagePayload::WireChunk(WireChunk {
                timestamp: Timeval { sec: 1, usec: 0 },
                payload: vec![0u8; 16],
            }),
        };
        ctrl.handle_message(msg).unwrap();
        assert!(audio_rx.try_recv().is_err(), "no decoder → no audio frame");
    }

    #[test]
    fn handle_wirechunk_skips_conversion_when_audio_queue_is_full() {
        let (event_tx, _event_rx) = mpsc::channel(8);
        let (audio_tx, mut audio_rx) = mpsc::channel(1);
        let time_provider = Arc::new(Mutex::new(TimeProvider::new()));
        let stream = Arc::new(Mutex::new(Stream::new(SampleFormat::new(48000, 16, 2))));
        let cfg = crate::ClientConfig {
            scheme: snapcast_proto::SCHEME_TCP.into(),
            host: "example.invalid".into(),
            ..Default::default()
        };
        let mut ctrl =
            Controller::new(cfg, event_tx, audio_tx, time_provider, Arc::clone(&stream)).unwrap();
        ctrl.decoder = Some(Box::new(NullDecoder::new()));
        ctrl.sample_format = SampleFormat::new(48000, 8, 2);
        ctrl.sample_encoding = SampleEncoding::PcmInt;

        ctrl.audio_tx
            .try_send(crate::AudioFrame {
                samples: vec![0.0],
                sample_rate: 48000,
                channels: 2,
                timestamp_usec: 0,
            })
            .unwrap();

        let msg = TypedMessage {
            base: base(MessageType::WireChunk),
            payload: MessagePayload::WireChunk(WireChunk {
                timestamp: Timeval { sec: 1, usec: 0 },
                payload: vec![1u8, 2, 3, 4],
            }),
        };
        assert!(ctrl.handle_message(msg).is_ok());

        assert!(audio_rx.try_recv().is_ok());
        assert!(audio_rx.try_recv().is_err());
    }

    // ---- init_audio_pipeline ----

    #[test]
    fn init_audio_pipeline_rejects_unknown_codec() {
        let (mut ctrl, _e, _a, _s) = make_controller();
        let header = CodecHeader {
            codec: "totally-bogus".into(),
            payload: vec![],
        };
        assert!(ctrl.init_audio_pipeline(&header).is_err());
    }

    #[test]
    fn init_audio_pipeline_accepts_null_codec_with_default_format() {
        let (mut ctrl, mut event_rx, _audio, stream) = make_controller();
        let header = CodecHeader {
            codec: "null".into(),
            payload: vec![0xDE, 0xAD, 0xBE, 0xEF],
        };
        ctrl.init_audio_pipeline(&header).unwrap();
        assert_eq!(ctrl.sample_format, snapcast_proto::DEFAULT_SAMPLE_FORMAT);
        assert_eq!(ctrl.sample_encoding, SampleEncoding::PcmInt);
        let events = drain_events(&mut event_rx);
        assert!(events.iter().any(|event| {
            matches!(
                event,
                ClientEvent::StreamStarted { codec, format }
                    if codec == "null" && *format == snapcast_proto::DEFAULT_SAMPLE_FORMAT
            )
        }));
        let stream = stream.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(stream.format(), snapcast_proto::DEFAULT_SAMPLE_FORMAT);
        assert_eq!(stream.encoding(), SampleEncoding::PcmInt);
    }

    #[test]
    fn cleanup_clears_server_settings_to_avoid_cross_session_state() {
        let (mut ctrl, _e, _a, _s) = make_controller();
        ctrl.server_settings = Some(ServerSettings {
            buffer_ms: 900,
            latency: 100,
            volume: 20,
            muted: true,
        });
        ctrl.cleanup();
        assert!(ctrl.server_settings.is_none());
    }

    #[test]
    fn first_time_reply_after_cleanup_uses_only_the_new_session() {
        let (mut ctrl, _events, _audio, _stream) = make_controller();
        let mut header = base(MessageType::Time);
        header.sent = Timeval::from_usec(1_000_000);
        header.received = Timeval::from_usec(1_000_500);
        let reply = |latency| TypedMessage {
            base: header.clone(),
            payload: MessagePayload::Time(Time {
                latency: Timeval::from_usec(latency),
            }),
        };
        let provider = Arc::clone(&ctrl.time_provider);
        for _ in 0..5 {
            ctrl.handle_message(reply(200)).unwrap();
        }
        assert_eq!(provider.lock().unwrap().diff_to_server_usec(), -150);

        ctrl.cleanup();
        assert_eq!(provider.lock().unwrap().diff_to_server_usec(), 0);
        ctrl.handle_message(reply(900)).unwrap();
        assert_eq!(provider.lock().unwrap().diff_to_server_usec(), 200);
    }

    #[test]
    fn emit_drops_when_event_channel_is_full() {
        let (event_tx, mut event_rx) = mpsc::channel(1);
        let (audio_tx, _audio_rx) = mpsc::channel(1);
        let time_provider = Arc::new(Mutex::new(TimeProvider::new()));
        let stream = Arc::new(Mutex::new(Stream::new(SampleFormat::new(48000, 16, 2))));
        let cfg = crate::ClientConfig {
            scheme: snapcast_proto::SCHEME_TCP.into(),
            host: "example.invalid".into(),
            ..Default::default()
        };
        let ctrl = Controller::new(cfg, event_tx, audio_tx, time_provider, stream).unwrap();

        ctrl.emit(ClientEvent::Disconnected {
            reason: "first".into(),
        });
        ctrl.emit(ClientEvent::Disconnected {
            reason: "second".into(),
        });

        let events = drain_events(&mut event_rx);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            ClientEvent::Disconnected { ref reason } if reason == "first"
        ));
    }

    // ---- session ----

    #[tokio::test]
    async fn run_without_host_bails_before_connecting() {
        let (event_tx, _event_rx) = mpsc::channel(8);
        let (_cmd_tx, cmd_rx) = mpsc::channel(8);
        let (audio_tx, _audio_rx) = mpsc::channel(8);
        let time_provider = Arc::new(Mutex::new(TimeProvider::new()));
        let stream = Arc::new(Mutex::new(Stream::new(SampleFormat::new(48000, 16, 2))));
        let cfg = crate::ClientConfig {
            scheme: snapcast_proto::SCHEME_TCP.into(),
            host: String::new(),
            ..Default::default()
        };
        let mut ctrl = Controller::new(cfg, event_tx, audio_tx, time_provider, stream).unwrap();
        let err = ctrl.run(cmd_rx).await.unwrap_err();
        assert!(err.to_string().contains("No server host configured"));
    }
}

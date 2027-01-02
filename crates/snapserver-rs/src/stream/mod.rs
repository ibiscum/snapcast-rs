//! Stream readers for the snapserver-rs binary.

use std::time::Duration;

use snapcast_server::time::ChunkTimestamper;
use snapcast_server::{AudioData, AudioFrame};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

pub(crate) mod airplay;
pub(crate) mod file;
pub(crate) mod librespot;
pub(crate) mod pipe;
pub(crate) mod process;
pub(crate) mod tcp;
pub(crate) mod uri;

/// Why [`pump_pcm`] returned.
pub(crate) enum PumpEnd {
    /// The source ended (EOF / disconnect / process exit). The caller may
    /// reopen the source and pump again.
    SourceEnded,
    /// The audio channel was closed (the consumer is gone). The caller should
    /// stop and clean up.
    TxClosed,
}

/// Read fixed-size PCM chunks from `reader`, timestamp them, and forward to `tx`.
///
/// The shared inner loop of every stream reader: each chunk is `chunk_bytes`
/// long (= `chunk_frames` frames) and is timestamped via `ts`. When `pace` is
/// `Some`, reads are rate-limited to that interval — used by the file reader so
/// a finite file plays back in real time; the other sources (pipe, socket,
/// child stdout) block naturally and pass `None`. Note: `tokio::time::interval`
/// yields immediately on first tick, so the first chunk is emitted right away.
pub(crate) async fn pump_pcm<R: AsyncRead + Unpin>(
    reader: &mut R,
    ts: &mut ChunkTimestamper,
    chunk_frames: usize,
    chunk_bytes: usize,
    tx: &mpsc::Sender<AudioFrame>,
    pace: Option<Duration>,
) -> PumpEnd {
    if chunk_bytes == 0 || chunk_frames == 0 {
        tracing::error!(
            chunk_bytes,
            chunk_frames,
            "invalid pump_pcm chunk parameters"
        );
        return PumpEnd::SourceEnded;
    }

    let mut buf = vec![0u8; chunk_bytes];
    let mut interval = pace.map(tokio::time::interval);
    let mut stats_last_log = std::time::Instant::now();
    let mut stats_chunks: u64 = 0;
    let mut stats_bytes: u64 = 0;
    loop {
        if let Some(iv) = interval.as_mut() {
            iv.tick().await;
        }
        if let Err(error) = reader.read_exact(&mut buf).await {
            if matches!(error.kind(), std::io::ErrorKind::UnexpectedEof) {
                tracing::debug!("stream source reached EOF");
            } else {
                tracing::warn!(error = %error, "stream read failed");
            }
            return PumpEnd::SourceEnded;
        }
        let frame = AudioFrame {
            timestamp_usec: ts.next(chunk_frames as u32),
            data: AudioData::Pcm(buf.clone()),
        };
        if tx.send(frame).await.is_err() {
            return PumpEnd::TxClosed;
        }
        stats_chunks = stats_chunks.saturating_add(1);
        stats_bytes = stats_bytes.saturating_add(chunk_bytes as u64);
        if stats_last_log.elapsed() >= Duration::from_secs(1) {
            tracing::debug!(
                chunks = stats_chunks,
                bytes = stats_bytes,
                chunk_frames,
                chunk_bytes,
                paced = pace.is_some(),
                "PCM ingest hot-path stats (1s)"
            );
            stats_last_log = std::time::Instant::now();
            stats_chunks = 0;
            stats_bytes = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pump_pcm_returns_source_ended_on_eof() {
        let mut reader = tokio::io::empty();
        let mut ts = ChunkTimestamper::new(48_000);
        let (tx, _rx) = mpsc::channel(1);
        let end = pump_pcm(&mut reader, &mut ts, 960, 960 * 4, &tx, None).await;
        assert!(matches!(end, PumpEnd::SourceEnded));
    }

    #[tokio::test]
    async fn pump_pcm_returns_tx_closed_when_consumer_gone() {
        let mut reader = tokio::io::repeat(0u8);
        let mut ts = ChunkTimestamper::new(48_000);
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let end = pump_pcm(&mut reader, &mut ts, 960, 960 * 4, &tx, None).await;
        assert!(matches!(end, PumpEnd::TxClosed));
    }

    #[tokio::test]
    async fn pump_pcm_rejects_zero_chunk_parameters() {
        let mut reader = tokio::io::repeat(0u8);
        let mut ts = ChunkTimestamper::new(48_000);
        let (tx, _rx) = mpsc::channel(1);
        let end = pump_pcm(&mut reader, &mut ts, 0, 0, &tx, None).await;
        assert!(matches!(end, PumpEnd::SourceEnded));
    }

    #[tokio::test]
    async fn pump_pcm_sends_expected_chunk_and_timestamp() {
        let payload = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut two_chunks = payload.clone();
        two_chunks.extend_from_slice(&payload);
        let mut ts = ChunkTimestamper::new(48_000);
        let (tx, mut rx) = mpsc::channel(2);

        let mut reader = std::io::Cursor::new(two_chunks);
        let pump =
            tokio::spawn(async move { pump_pcm(&mut reader, &mut ts, 2, 8, &tx, None).await });
        let frame1 = rx.recv().await.expect("expected first frame");
        let frame2 = rx.recv().await.expect("expected second frame");
        match frame1.data {
            AudioData::Pcm(bytes) => assert_eq!(bytes, payload),
            other => panic!("expected PCM frame data, got {other:?}"),
        }
        assert_eq!(frame2.timestamp_usec - frame1.timestamp_usec, 41);

        drop(rx);
        let end = pump.await.expect("pump task join failed");
        assert!(matches!(end, PumpEnd::TxClosed | PumpEnd::SourceEnded));
    }

    #[tokio::test]
    async fn pump_pcm_with_pace_emits_first_chunk_immediately() {
        let payload = vec![42u8; 8];
        let mut reader = std::io::Cursor::new(payload);
        let mut ts = ChunkTimestamper::new(48_000);
        let (tx, mut rx) = mpsc::channel(1);

        let _pump = tokio::spawn(async move {
            pump_pcm(
                &mut reader,
                &mut ts,
                2,
                8,
                &tx,
                Some(Duration::from_secs(60)),
            )
            .await
        });

        let frame = tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .expect("first paced chunk should not wait for full interval")
            .expect("expected first frame");
        assert!(matches!(frame.data, AudioData::Pcm(_)));
    }
}

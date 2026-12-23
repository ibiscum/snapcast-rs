//! Librespot stream reader — spawns librespot, parses metadata from stderr.

use anyhow::{Result, ensure};
use snapcast_proto::SampleFormat;
use snapcast_server::AudioFrame;
use snapcast_server::time::ChunkTimestamper;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::uri::StreamUri;
use super::{PumpEnd, pump_pcm};

struct LibrespotArgInputs<'a> {
    devicename: &'a str,
    bitrate: &'a str,
    username: &'a str,
    password: &'a str,
    cache: &'a str,
    volume: &'a str,
    normalize: bool,
    autoplay: bool,
}

/// Start librespot and read PCM from stdout, metadata from stderr.
pub fn start(
    uri: StreamUri,
    format: SampleFormat,
    tx: mpsc::Sender<AudioFrame>,
    meta_tx: mpsc::Sender<(String, String)>,
) -> Result<JoinHandle<()>> {
    let devicename = uri.param("devicename").unwrap_or("Snapcast").to_string();
    let bitrate = uri.param("bitrate").unwrap_or("320").to_string();
    let username = uri.param("username").unwrap_or("").to_string();
    let password = uri.param("password").unwrap_or("").to_string();
    let cache = uri.param("cache").unwrap_or("").to_string();
    let volume = uri.param("volume").unwrap_or("100").to_string();
    let normalize = parse_bool_param(&uri, "normalize", false)?;
    let autoplay = parse_bool_param(&uri, "autoplay", false)?;
    let (args, log_args) = build_librespot_args(LibrespotArgInputs {
        devicename: &devicename,
        bitrate: &bitrate,
        username: &username,
        password: &password,
        cache: &cache,
        volume: &volume,
        normalize,
        autoplay,
    })?;

    let frame_size = format.frame_size() as usize;
    ensure!(
        format.rate() > 0,
        "librespot stream requires sample rate > 0"
    );
    ensure!(
        frame_size > 0,
        "librespot stream requires non-zero frame size"
    );
    let chunk_bytes = (format.rate() as usize * frame_size * 20) / 1000;
    ensure!(chunk_bytes > 0, "librespot stream chunk size must be > 0");
    let chunk_frames = chunk_bytes / frame_size;
    ensure!(
        chunk_frames > 0,
        "librespot stream chunk frames must be > 0"
    );

    Ok(tokio::spawn(async move {
        let mut ts = ChunkTimestamper::new(format.rate());
        loop {
            tracing::info!(args = ?log_args, "Starting librespot");
            let Ok(mut child) = Command::new("librespot")
                .args(&args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
            else {
                tracing::error!("Failed to start librespot");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            };

            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill().await;
                continue;
            };
            let stderr = child.stderr.take();

            // Spawn stderr metadata parser
            let meta_tx2 = meta_tx.clone();
            if let Some(stderr) = stderr {
                tokio::spawn(async move {
                    parse_librespot_stderr(stderr, meta_tx2).await;
                });
            }

            // Read PCM from stdout
            let mut reader = BufReader::new(stdout);
            if let PumpEnd::TxClosed =
                pump_pcm(&mut reader, &mut ts, chunk_frames, chunk_bytes, &tx, None).await
            {
                let _ = child.kill().await;
                return;
            }

            let _ = child.kill().await;
            tracing::info!("librespot exited, restarting");
            ts.reset();
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }))
}

fn parse_bool_param(uri: &StreamUri, key: &str, default: bool) -> Result<bool> {
    let Some(value) = uri.param(key) else {
        return Ok(default);
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => anyhow::bail!("invalid librespot {key} value '{other}': expected true or false"),
    }
}

fn build_librespot_args(input: LibrespotArgInputs<'_>) -> Result<(Vec<String>, Vec<String>)> {
    let mut args = vec![
        "--name".into(),
        input.devicename.into(),
        "--bitrate".into(),
        input.bitrate.into(),
        "--backend".into(),
        "pipe".into(),
        "--initial-volume".into(),
        input.volume.into(),
        "--verbose".into(),
    ];
    let mut log_args = args.clone();

    if !input.username.is_empty() && !input.password.is_empty() {
        args.extend([
            "--username".into(),
            input.username.into(),
            "--password".into(),
            input.password.into(),
        ]);
        log_args.extend([
            "--username".into(),
            input.username.into(),
            "--password".into(),
            "******".into(),
        ]);
    } else if !input.username.is_empty() || !input.password.is_empty() {
        anyhow::bail!(
            "invalid librespot credentials: both username and password must be provided together"
        );
    }

    if !input.cache.is_empty() {
        args.extend(["--cache".into(), input.cache.into()]);
        log_args.extend(["--cache".into(), input.cache.into()]);
    }
    if input.normalize {
        args.push("--enable-volume-normalisation".into());
        log_args.push("--enable-volume-normalisation".into());
    }
    if input.autoplay {
        args.extend(["--autoplay".into(), "on".into()]);
        log_args.extend(["--autoplay".into(), "on".into()]);
    }
    Ok((args, log_args))
}

fn parse_librespot_loaded_title(line: &str) -> Option<String> {
    if !line.contains("librespot_playback::player") || !line.contains("ms) loaded") {
        return None;
    }

    let start = line.find('<')?;
    let end = line[start + 1..].find('>')? + start + 1;
    if start >= end {
        return None;
    }
    let title = line[start + 1..end].trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

/// Parse librespot stderr for track metadata.
/// Format: `[...INFO  librespot_playback::player] <Track Name> (123456 ms) loaded`
async fn parse_librespot_stderr<R: AsyncRead + Unpin>(
    stderr: R,
    meta_tx: mpsc::Sender<(String, String)>,
) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(title) = parse_librespot_loaded_title(&line) {
            tracing::info!(title, "Librespot: track loaded");
            let _ = meta_tx.send(("title".into(), title)).await;
        }
        // Forward log lines at appropriate level
        if line.contains("ERROR") {
            tracing::error!(target: "librespot", "{line}");
        } else if line.contains("WARN") {
            tracing::warn!(target: "librespot", "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_librespot_args_masks_password_in_logs() {
        let (args, log_args) = build_librespot_args(LibrespotArgInputs {
            devicename: "Snapcast",
            bitrate: "320",
            username: "alice",
            password: "secret",
            cache: "",
            volume: "100",
            normalize: false,
            autoplay: false,
        })
        .unwrap();
        assert!(args.windows(2).any(|w| w == ["--password", "secret"]));
        assert!(log_args.windows(2).any(|w| w == ["--password", "******"]));
    }

    #[test]
    fn build_librespot_args_rejects_partial_credentials() {
        let err = build_librespot_args(LibrespotArgInputs {
            devicename: "Snapcast",
            bitrate: "320",
            username: "alice",
            password: "",
            cache: "",
            volume: "100",
            normalize: false,
            autoplay: false,
        })
        .unwrap_err();
        assert!(err.to_string().contains("must be provided together"));
    }

    #[test]
    fn parse_librespot_loaded_title_extracts_title() {
        let line = "[INFO librespot_playback::player] <Song Name> (123456 ms) loaded";
        assert_eq!(
            parse_librespot_loaded_title(line).as_deref(),
            Some("Song Name")
        );
    }

    #[test]
    fn parse_librespot_loaded_title_rejects_non_matching_lines() {
        assert!(parse_librespot_loaded_title("no metadata").is_none());
        assert!(parse_librespot_loaded_title("<x> loaded").is_none());
        assert!(parse_librespot_loaded_title("<> (100 ms) loaded").is_none());
        assert!(
            parse_librespot_loaded_title("[INFO some_other_module] <Song Name> (123456 ms) loaded")
                .is_none()
        );
    }

    #[test]
    fn parse_librespot_loaded_title_trims_whitespace() {
        let line = "[INFO librespot_playback::player] <  Song Name  > (123456 ms) loaded";
        assert_eq!(
            parse_librespot_loaded_title(line).as_deref(),
            Some("Song Name")
        );
    }

    #[test]
    fn parse_bool_param_accepts_defaults_and_case_insensitive_values() {
        let uri = StreamUri::parse("librespot:///librespot").unwrap();
        assert!(!parse_bool_param(&uri, "normalize", false).unwrap());
        assert!(parse_bool_param(&uri, "normalize", true).unwrap());

        let uri =
            StreamUri::parse("librespot:///librespot?normalize=TrUe&autoplay=%20false%20").unwrap();
        assert!(parse_bool_param(&uri, "normalize", false).unwrap());
        assert!(!parse_bool_param(&uri, "autoplay", true).unwrap());
    }

    #[test]
    fn parse_bool_param_rejects_invalid_values() {
        let uri = StreamUri::parse("librespot:///librespot?normalize=1").unwrap();
        let err = parse_bool_param(&uri, "normalize", false).unwrap_err();
        assert!(err.to_string().contains("expected true or false"));
    }
}

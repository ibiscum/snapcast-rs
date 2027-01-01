//! CLI argument parsing — maps command-line args to [`ClientSettings`].

use std::{net::Ipv6Addr, path::PathBuf};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, FromArgMatches, Parser};

use snapcast_client::config::{self, Auth, ClientSettings, MixerMode, ServerSettings};

/// Snapcast client — synchronized multiroom audio player.
#[derive(Parser, Debug)]
#[command(
    version,
    about,
    after_help = "\
  With 'url' = <scheme>://<snapserver hostname or IP address>[:port]\n\
  Supported schemes: tcp://, ws://, wss://\n\
  For example: 'tcp://192.168.1.1:1704', 'ws://snapserver.local:1780', or 'wss://[::1]:1788'\n\
  If 'url' is not configured, snapclient defaults to 'tcp://_snapcast._tcp'\n\
  when mDNS is enabled; otherwise an explicit URL is required."
)]
pub struct Cli {
    /// Snapserver URL: `<scheme>://<host>[:<port>]` where scheme is tcp|ws|wss
    pub url: Option<String>,

    /// Deprecated: server hostname or IP (prefer positional URL)
    #[arg(long, hide = true)]
    pub host: Option<String>,

    /// Deprecated: server port (prefer positional URL)
    #[arg(long, hide = true)]
    pub port: Option<u16>,

    /// Instance id when running multiple instances on the same host
    #[arg(short, long, default_value_t = 1)]
    pub instance: u32,

    /// Unique host id (default: MAC address)
    #[arg(long = "hostID", default_value = "")]
    pub host_id: String,

    /// Client certificate chain (PEM) for wss client authentication
    #[arg(long = "cert")]
    pub certificate: Option<PathBuf>,

    /// Client private key file (PEM) for wss client authentication
    #[arg(long = "cert-key")]
    pub certificate_key: Option<PathBuf>,

    /// Client private key password (encrypted keys currently unsupported)
    #[arg(long = "key-password")]
    pub key_password: Option<String>,

    /// Server CA certificate chain (PEM) for wss server verification
    #[arg(long = "server-cert", require_equals = true)]
    pub server_certificate: Option<Option<PathBuf>>,

    /// List PCM devices
    #[arg(short, long)]
    pub list: bool,

    /// PCM output device selector: "default", CPAL device index, or device name
    #[arg(short, long, default_value = "default")]
    pub soundcard: String,

    /// Additional latency of the audio device (ms)
    #[arg(long, default_value_t = 0)]
    pub latency: i32,

    /// Requested output format (manual override is unsupported)
    #[arg(long)]
    pub sampleformat: Option<String>,

    /// Audio player backend (`cpal` always; `alsa` on Linux with `alsa-backend`)
    #[arg(long, default_value = "")]
    pub player: String,

    /// Mixer mode: `software|hardware|script|none[:<params>]`
    #[arg(long, default_value = "software")]
    pub mixer: String,

    /// Daemonize; set optional priority (-20 to 19) with --daemon=<priority>
    #[cfg(unix)]
    #[arg(short, long, require_equals = true, allow_negative_numbers = true)]
    pub daemon: Option<Option<i32>>,

    /// Daemon user or group override (unsupported)
    #[cfg(unix)]
    #[arg(long)]
    pub user: Option<String>,

    /// Log filter: <tag>:<level>[,<tag>:<level>]* (overridden by nonblank RUST_LOG)
    #[arg(long, default_value = "*:info")]
    pub logfilter: String,

    /// Pre-shared key for f32lz4e decryption (default: built-in key)
    #[cfg(feature = "encryption")]
    #[arg(long)]
    pub encryption_psk: Option<String>,
}

impl Cli {
    /// Parse CLI args with dynamic version text that includes compile-time options.
    pub fn parse_with_build_info() -> Self {
        let version: &'static str = Box::leak(version_with_compile_options().into_boxed_str());
        let mut cmd = Self::command();
        cmd = cmd.version(version).long_version(version);
        let matches = cmd.get_matches();
        Self::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
    }

    /// Parse CLI args and build a [`ClientSettings`].
    pub fn into_settings(self) -> Result<ClientSettings> {
        let player_name = normalized_player_name(&self.player)?;
        anyhow::ensure!(
            self.sampleformat.is_none(),
            "--sampleformat is not supported; the player negotiates the output format"
        );
        #[cfg(unix)]
        anyhow::ensure!(
            self.user.is_none(),
            "--user is not supported; start snapclient-rs as the intended user instead"
        );

        let mut server = match self.url.as_deref() {
            Some(url) => parse_url(url)?,
            None => {
                if self.host.is_some() || self.port.is_some() {
                    let mut server = ServerSettings {
                        scheme: snapcast_proto::SCHEME_TCP.into(),
                        host: String::new(),
                        port: snapcast_proto::DEFAULT_STREAM_PORT,
                        ..ServerSettings::default()
                    };
                    server.host = match self.host.as_deref() {
                        Some(host) => {
                            let trimmed = host.trim();
                            anyhow::ensure!(!trimmed.is_empty(), "--host must not be empty");
                            anyhow::ensure!(
                                !host.contains(char::is_whitespace),
                                "--host must not contain whitespace"
                            );
                            trimmed.to_string()
                        }
                        None => {
                            #[cfg(feature = "mdns")]
                            {
                                "_snapcast._tcp".into()
                            }
                            #[cfg(not(feature = "mdns"))]
                            {
                                bail!(
                                    "Snapserver host not configured; pass --host or URL like tcp://host:1704"
                                );
                            }
                        }
                    };
                    if let Some(port) = self.port {
                        server.port = port;
                    }
                    server
                } else {
                    #[cfg(feature = "mdns")]
                    {
                        default_server_settings()
                    }
                    #[cfg(not(feature = "mdns"))]
                    {
                        bail!(
                            "Snapserver URL not configured and mDNS is not enabled; pass URL like tcp://host:1704"
                        );
                    }
                }
            }
        };
        let uses_wss = server.scheme == snapcast_proto::SCHEME_WSS;
        for (option, supplied) in [
            ("--cert", self.certificate.is_some()),
            ("--cert-key", self.certificate_key.is_some()),
            ("--key-password", self.key_password.is_some()),
            ("--server-cert", self.server_certificate.is_some()),
        ] {
            anyhow::ensure!(uses_wss || !supplied, "{option} requires wss:// transport");
        }
        anyhow::ensure!(
            self.certificate.is_some() == self.certificate_key.is_some(),
            "both --cert and --cert-key are required for WSS client authentication"
        );
        anyhow::ensure!(
            self.key_password.is_none()
                || (self.certificate.is_some() && self.certificate_key.is_some()),
            "--key-password requires both --cert and --cert-key"
        );
        if let Some(cert) = self.certificate {
            server.certificate = Some(cert);
        }
        if let Some(key) = self.certificate_key {
            server.certificate_key = Some(key);
        }
        if let Some(password) = self.key_password {
            server.key_password = Some(password);
        }
        if let Some(server_cert) = self.server_certificate.flatten() {
            server.server_certificate = Some(server_cert);
        }

        // Mixer
        let mixer = self.mixer.trim();
        let (mixer_mode_str, mixer_param) = mixer
            .split_once(':')
            .map(|(m, p)| (m.trim(), p.trim().to_string()))
            .unwrap_or((mixer, String::new()));
        let mixer_mode = if mixer_mode_str.eq_ignore_ascii_case("software") {
            MixerMode::Software
        } else if mixer_mode_str.eq_ignore_ascii_case("hardware") {
            MixerMode::Hardware
        } else if mixer_mode_str.eq_ignore_ascii_case("script") {
            MixerMode::Script
        } else if mixer_mode_str.eq_ignore_ascii_case("none") {
            MixerMode::None
        } else {
            bail!("unknown mixer mode: {mixer_mode_str}");
        };

        #[cfg(unix)]
        if let Some(Some(priority)) = self.daemon {
            anyhow::ensure!(
                (-20..=19).contains(&priority),
                "invalid daemon priority {priority}; expected range -20..=19"
            );
        }

        Ok(ClientSettings {
            instance: self.instance,
            host_id: self.host_id,
            server,
            player: config::PlayerSettings {
                player_name,
                latency: self.latency,
                pcm_device: config::PcmDevice {
                    idx: self.soundcard.parse::<i32>().unwrap_or(-1),
                    name: self.soundcard,
                    description: String::new(),
                },
                mixer: config::MixerSettings {
                    mode: mixer_mode,
                    parameter: mixer_param,
                },
                ..Default::default()
            },
            logging: config::LoggingSettings {
                filter: self.logfilter,
                ..Default::default()
            },
            #[cfg(unix)]
            daemon: self.daemon.map(|priority| config::DaemonSettings {
                priority: priority.or(Some(-3)),
                user: None,
            }),
        })
    }
}

fn normalized_player_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let (name, params) = trimmed
        .split_once(':')
        .map_or((trimmed, None), |(name, params)| (name, Some(params)));
    anyhow::ensure!(
        params.is_none(),
        "--player only supports backend names without parameters"
    );
    match name {
        "" | "cpal" => Ok("cpal".to_string()),
        "alsa" => {
            #[cfg(all(target_os = "linux", feature = "alsa-backend"))]
            {
                Ok("alsa".to_string())
            }
            #[cfg(not(all(target_os = "linux", feature = "alsa-backend")))]
            {
                bail!("--player 'alsa' requires Linux with feature `alsa-backend`")
            }
        }
        other => bail!("unsupported --player backend '{other}'"),
    }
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
    let mut options = Vec::with_capacity(10);
    #[cfg(feature = "mdns")]
    options.push("feature=mdns");
    #[cfg(feature = "f32lz4")]
    options.push("feature=f32lz4");
    #[cfg(feature = "websocket")]
    options.push("feature=websocket");
    #[cfg(feature = "tls")]
    options.push("feature=tls");
    #[cfg(feature = "resampler")]
    options.push("feature=resampler");
    #[cfg(feature = "adaptive-resampling")]
    options.push("feature=adaptive-resampling");
    #[cfg(feature = "custom-protocol")]
    options.push("feature=custom-protocol");
    #[cfg(feature = "encryption")]
    options.push("feature=encryption");
    #[cfg(feature = "flac-rusty-decode")]
    options.push("feature=flac-rusty-decode");
    #[cfg(feature = "alsa-backend")]
    options.push("feature=alsa-backend");
    options
}

#[cfg(feature = "mdns")]
fn default_server_settings() -> ServerSettings {
    ServerSettings {
        scheme: snapcast_proto::SCHEME_TCP.into(),
        host: "_snapcast._tcp".into(),
        port: snapcast_proto::DEFAULT_STREAM_PORT,
        ..ServerSettings::default()
    }
}

/// Parse a snapcast URL into [`ServerSettings`].
fn parse_url(url: &str) -> Result<ServerSettings> {
    let mut settings = ServerSettings::default();

    let Some((scheme, rest)) = url.split_once("://") else {
        bail!("invalid URL, expected <scheme>://<host>[:port]: {url}");
    };

    let default_port = match scheme {
        snapcast_proto::SCHEME_TCP | snapcast_proto::SCHEME_WS | snapcast_proto::SCHEME_WSS => {
            settings.scheme = scheme.to_string();
            match scheme {
                snapcast_proto::SCHEME_TCP => snapcast_proto::DEFAULT_STREAM_PORT,
                snapcast_proto::SCHEME_WS => 1780,
                snapcast_proto::SCHEME_WSS => snapcast_proto::DEFAULT_WSS_PORT,
                _ => unreachable!(),
            }
        }
        _ => bail!("unsupported scheme: {scheme} (expected tcp, ws, or wss)"),
    };

    // Keep only URI authority and ignore path/query/fragment.
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .expect("split always returns at least one segment");

    // Extract optional user:password@
    let rest = if let Some((userinfo, host_part)) = authority.rsplit_once('@') {
        let (user, password) = userinfo
            .split_once(':')
            .context("invalid credentials, expected user:password@host")?;
        settings.auth = Some(Auth {
            scheme: "Basic".into(),
            param: base64_encode_credentials(user, password),
        });
        host_part
    } else {
        authority
    };

    let (host, port) = parse_host_port(rest, default_port)?;
    settings.host = host;
    settings.port = port;

    Ok(settings)
}

fn parse_host_port(input: &str, default_port: u16) -> Result<(String, u16)> {
    anyhow::ensure!(!input.is_empty(), "missing host");
    anyhow::ensure!(
        !input.contains(char::is_whitespace),
        "invalid host: whitespace is not allowed"
    );

    if let Some(stripped) = input.strip_prefix('[') {
        let (host, tail) = stripped
            .split_once(']')
            .context("invalid IPv6 host, missing closing ']'")?;
        let address = if let Some((address, zone)) = host.split_once('%') {
            anyhow::ensure!(
                !zone.is_empty()
                    && !zone.contains(['%', ':', '[', ']', '/', '?', '#'])
                    && !zone.contains(char::is_whitespace),
                "invalid IPv6 scope identifier"
            );
            address
        } else {
            host
        };
        address
            .parse::<Ipv6Addr>()
            .context("invalid bracketed IPv6 host")?;
        let port = if tail.is_empty() {
            default_port
        } else {
            let Some(port_str) = tail.strip_prefix(':') else {
                bail!("invalid IPv6 host suffix: {tail}");
            };
            parse_port_or_default(port_str, default_port)?
        };
        return Ok((host.to_string(), port));
    }

    if input.matches(':').count() == 1 {
        let (host, port_str) = input
            .rsplit_once(':')
            .expect("counted exactly one ':' before splitting");
        anyhow::ensure!(!host.is_empty(), "missing host");
        return Ok((
            host.to_string(),
            parse_port_or_default(port_str, default_port)?,
        ));
    }

    // No colons — plain hostname or IPv4
    if !input.contains(':') {
        return Ok((input.to_string(), default_port));
    }

    // Multiple colons without brackets — bare IPv6. Accept only if valid IPv6.
    // If the user intended a port, they must use bracket notation: [::1]:1704
    anyhow::ensure!(
        input.parse::<Ipv6Addr>().is_ok(),
        "ambiguous IPv6 address with port — use bracket notation: tcp://[{input}]:port"
    );
    Ok((input.to_string(), default_port))
}

fn parse_port(port_str: &str) -> Result<u16> {
    anyhow::ensure!(!port_str.is_empty(), "missing port");
    let port: u16 = port_str
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid port: {port_str}"))?;
    anyhow::ensure!(port != 0, "invalid port: {port_str}");
    Ok(port)
}

fn parse_port_or_default(port_str: &str, default_port: u16) -> Result<u16> {
    if port_str.is_empty() {
        anyhow::bail!("missing port");
    }
    match parse_port(port_str) {
        Ok(port) => Ok(port),
        Err(_) => Ok(default_port),
    }
}

fn base64_encode_credentials(user: &str, password: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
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
    fn parse_tcp_url() {
        let s = parse_url("tcp://192.168.1.1:1704").unwrap();
        assert_eq!(s.scheme, "tcp");
        assert_eq!(s.host, "192.168.1.1");
        assert_eq!(s.port, 1704);
        assert!(s.auth.is_none());
    }

    #[test]
    fn parse_ipv6_url() {
        let s = parse_url("tcp://[::1]:1704").unwrap();
        assert_eq!(s.scheme, "tcp");
        assert_eq!(s.host, "::1");
        assert_eq!(s.port, 1704);
    }

    #[test]
    fn parse_ipv6_url_default_port() {
        let s = parse_url("tcp://::1").unwrap();
        assert_eq!(s.host, "::1");
        assert_eq!(s.port, 1704);
    }

    #[test]
    fn parse_ipv6_ambiguous_with_port_rejected() {
        // "::1:99999" is not a valid IPv6 address, so it's rejected as ambiguous
        let err = parse_url("tcp://::1:99999").unwrap_err();
        assert!(err.to_string().contains("bracket notation"));
    }

    #[test]
    fn parse_url_with_credentials() {
        let s = parse_url("tcp://user:pass@myhost:1704").unwrap();
        assert_eq!(s.host, "myhost");
        let auth = s.auth.unwrap();
        assert_eq!(auth.scheme, "Basic");
        assert_eq!(auth.param, "dXNlcjpwYXNz");
    }

    #[test]
    fn parse_invalid_scheme() {
        assert!(parse_url("http://localhost").is_err());
    }

    #[test]
    fn parse_websocket_schemes() {
        let ws = parse_url("ws://homeserver.local").unwrap();
        assert_eq!(ws.scheme, "ws");
        assert_eq!(ws.host, "homeserver.local");
        assert_eq!(ws.port, 1780);
        let wss = parse_url("wss://secure.host:1788").unwrap();
        assert_eq!(wss.scheme, "wss");
        assert_eq!(wss.host, "secure.host");
        assert_eq!(wss.port, 1788);
    }

    #[test]
    fn parse_invalid_url() {
        assert!(parse_url("garbage").is_err());
    }

    #[test]
    fn parse_hostname_with_default_port() {
        let s = parse_url("tcp://snapserver.local").unwrap();
        assert_eq!(s.scheme, "tcp");
        assert_eq!(s.host, "snapserver.local");
        assert_eq!(s.port, 1704);
    }

    #[test]
    fn deprecated_host_port_options_map_to_tcp_server_settings() {
        let cli = Cli::parse_from([
            "snapclient-rs",
            "--host",
            "legacy-host.local",
            "--port",
            "1804",
        ]);
        let settings = cli.into_settings().unwrap();
        assert_eq!(settings.server.scheme, "tcp");
        assert_eq!(settings.server.host, "legacy-host.local");
        assert_eq!(settings.server.port, 1804);
    }

    #[test]
    fn deprecated_host_rejects_whitespace_for_consistent_host_validation() {
        for host in [" host", "host name", "host\tname"] {
            let err = Cli::try_parse_from(["snapclient-rs", "--host", host, "--port", "1704"])
                .unwrap()
                .into_settings()
                .unwrap_err()
                .to_string();
            assert!(err.contains("--host must not contain whitespace"), "{host}");
        }
    }

    #[test]
    fn explicit_url_takes_precedence_over_deprecated_host_port() {
        let cli = Cli::parse_from([
            "snapclient-rs",
            "--host",
            "legacy-host.local",
            "--port",
            "1804",
            "tcp://primary-host.local:1704",
        ]);
        let settings = cli.into_settings().unwrap();
        assert_eq!(settings.server.scheme, "tcp");
        assert_eq!(settings.server.host, "primary-host.local");
        assert_eq!(settings.server.port, 1704);
    }

    #[test]
    fn parse_url_ignores_invalid_ports_like_upstream_stream_uri_tests() {
        for url in [
            "tcp://localhost:-1/path",
            "tcp://localhost:abc/path",
            "tcp://localhost:70000/path",
            "tcp://localhost:0/path",
        ] {
            let settings = parse_url(url).unwrap();
            assert_eq!(settings.host, "localhost");
            assert_eq!(settings.port, 1704);
        }
    }

    #[test]
    fn parse_url_accepts_max_valid_port_like_upstream_stream_uri_tests() {
        let settings = parse_url("tcp://localhost:65535/path").unwrap();
        assert_eq!(settings.host, "localhost");
        assert_eq!(settings.port, 65535);
    }

    #[test]
    #[cfg(feature = "mdns")]
    fn omitted_url_defaults_to_mdns_service_uri() {
        let cli = Cli::parse_from(["snapclient-rs"]);
        assert!(cli.url.is_none());
        let settings = cli.into_settings().unwrap();
        assert_eq!(settings.server.scheme, "tcp");
        assert_eq!(settings.server.host, "_snapcast._tcp");
        assert_eq!(settings.server.port, 1704);
    }

    #[cfg(not(feature = "mdns"))]
    #[test]
    fn omitted_url_without_mdns_is_rejected() {
        let cli = Cli::parse_from(["snapclient-rs"]);
        let err = cli.into_settings().unwrap_err().to_string();
        assert!(err.contains("Snapserver URL not configured"));
    }

    #[test]
    fn parse_mdns_service_identifier_url() {
        let s = parse_url("tcp://_snapcast._tcp").unwrap();
        assert_eq!(s.scheme, "tcp");
        assert_eq!(s.host, "_snapcast._tcp");
        assert_eq!(s.port, 1704);
    }

    #[test]
    fn parse_url_missing_host_is_invalid() {
        assert!(parse_url("tcp://").is_err());
    }

    #[test]
    fn parse_url_rejects_whitespace_in_host() {
        for url in [
            "tcp:// host",
            "tcp://host name",
            "tcp://host\tname",
            "tcp://[fe80::1%wlan 0]:1704",
        ] {
            let err = parse_url(url).unwrap_err();
            assert!(err.to_string().contains("whitespace"), "{url}");
        }
    }

    #[test]
    fn bracketed_hosts_require_ipv6_and_preserve_scope() {
        for url in [
            "tcp://[not-ipv6]:1704",
            "tcp://[192.0.2.1]:1704",
            "tcp://[]:1704",
            "tcp://[fe80::1%]:1704",
        ] {
            assert!(parse_url(url).is_err(), "{url}");
        }
        let settings = parse_url("tcp://[fe80::1234%wlan0]:1800").unwrap();
        assert_eq!(settings.host, "fe80::1234%wlan0");
        assert_eq!(settings.port, 1800);
    }

    #[test]
    fn cli_into_settings_mixer() {
        let cli = Cli::parse_from(["snapclient-rs", "--mixer", "hardware:hw:0"]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.player.mixer.mode, MixerMode::Hardware);
        assert_eq!(s.player.mixer.parameter, "hw:0");
    }

    #[test]
    fn cli_into_settings_mixer_mode_names_are_case_insensitive() {
        let cases = [
            ("SOFTWARE", MixerMode::Software, ""),
            ("HaRdWaRe:Master", MixerMode::Hardware, "Master"),
            ("ScRiPt:/bin/echo", MixerMode::Script, "/bin/echo"),
            ("NoNe", MixerMode::None, ""),
        ];
        for (mixer, mode, parameter) in cases {
            let cli = Cli::parse_from(["snapclient-rs", "--mixer", mixer, "tcp://localhost:1704"]);
            let settings = cli.into_settings().unwrap();
            assert_eq!(settings.player.mixer.mode, mode, "{mixer}");
            assert_eq!(settings.player.mixer.parameter, parameter, "{mixer}");
        }
    }

    #[test]
    fn cli_into_settings_mixer_tolerates_whitespace_around_mode_and_parameter() {
        let cli = Cli::parse_from([
            "snapclient-rs",
            "--mixer",
            "  HaRdWaRe :  Master  ",
            "tcp://localhost:1704",
        ]);
        let settings = cli.into_settings().unwrap();
        assert_eq!(settings.player.mixer.mode, MixerMode::Hardware);
        assert_eq!(settings.player.mixer.parameter, "Master");
    }

    #[cfg(feature = "adaptive-resampling")]
    #[test]
    fn compile_time_options_include_adaptive_resampling_when_enabled() {
        assert!(compile_time_options().contains(&"feature=adaptive-resampling"));
    }

    #[test]
    fn cli_into_settings_supported_playback_options() {
        let cli = Cli::parse_from([
            "snapclient-rs",
            "--instance",
            "2",
            "--hostID",
            "my-id",
            "--player",
            "cpal",
            "--latency",
            "50",
            "--soundcard",
            "default",
            "--logfilter",
            "*:debug",
            "tcp://localhost:1704",
        ]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.instance, 2);
        assert_eq!(s.host_id, "my-id");
        assert_eq!(s.player.player_name, "cpal");
        assert_eq!(s.player.latency, 50);
        assert_eq!(s.player.pcm_device.name, "default");
        assert_eq!(s.logging.sink, "stdout");
        assert_eq!(s.logging.filter, "*:debug");
    }

    #[test]
    fn cli_into_settings_defaults_empty_player_to_cpal() {
        let cli = Cli::parse_from(["snapclient-rs", "tcp://localhost:1704"]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.player.player_name, "cpal");
    }

    #[cfg(all(target_os = "linux", feature = "alsa-backend"))]
    #[test]
    fn cli_into_settings_accepts_alsa_backend_when_enabled() {
        let cli = Cli::parse_from(["snapclient-rs", "--player", "alsa", "tcp://localhost:1704"]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.player.player_name, "alsa");
    }

    #[test]
    fn cli_into_settings_accepts_named_soundcard_selector() {
        let cli = Cli::parse_from([
            "snapclient-rs",
            "--soundcard",
            "USB DAC",
            "tcp://localhost:1704",
        ]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.player.pcm_device.name, "USB DAC");
        assert_eq!(s.player.pcm_device.idx, -1);
    }

    #[test]
    fn cli_rejects_unsupported_playback_options_and_tls_on_non_wss() {
        for (option, value, diagnostic) in [
            ("--cert", "client.pem", "requires wss"),
            ("--cert-key", "client.key", "requires wss"),
            ("--key-password", "example", "requires wss"),
            ("--player", "cpal:buffer=100", "without parameters"),
            ("--sampleformat", "48000:16:2", "is not supported"),
        ] {
            let err = Cli::try_parse_from(["snapclient-rs", option, value, "tcp://server:1704"])
                .unwrap()
                .into_settings()
                .unwrap_err()
                .to_string();
            assert!(err.contains(option) && err.contains(diagnostic), "{err}");
        }

        #[cfg(not(all(target_os = "linux", feature = "alsa-backend")))]
        {
            let err =
                Cli::try_parse_from(["snapclient-rs", "--player", "alsa", "tcp://server:1704"])
                    .unwrap()
                    .into_settings()
                    .unwrap_err()
                    .to_string();
            assert!(err.contains("--player 'alsa' requires Linux with feature `alsa-backend`"));
        }
    }

    #[test]
    fn cli_list_flag() {
        let cli = Cli::parse_from(["snapclient-rs", "--list"]);
        assert!(cli.list);
    }

    #[test]
    fn cli_rejects_removed_logsink_option() {
        let err =
            Cli::try_parse_from(["snapclient-rs", "--logsink", "stderr", "tcp://server:1704"])
                .unwrap_err()
                .to_string();
        assert!(err.contains("unexpected argument '--logsink'"), "{err}");
    }

    #[test]
    fn cli_server_cert_never_consumes_the_url_and_is_rejected_for_tcp() {
        let url = "tcp://server:1704";
        for (arg, path) in [
            ("--server-cert", None),
            ("--server-cert=ca.pem", Some(PathBuf::from("ca.pem"))),
        ] {
            let cli = Cli::try_parse_from(["snapclient-rs", arg, url]).unwrap();
            assert_eq!(cli.url.as_deref(), Some(url));
            assert_eq!(cli.server_certificate, Some(path));
            let err = cli.into_settings().unwrap_err().to_string();
            assert!(err.contains("--server-cert requires wss"), "{err}");
        }
    }

    #[test]
    fn cli_accepts_wss_tls_options() {
        let cli = Cli::parse_from([
            "snapclient-rs",
            "--server-cert=ca.pem",
            "--cert",
            "client.pem",
            "--cert-key",
            "client.key",
            "--key-password",
            "secret",
            "wss://secure.host",
        ]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.server.scheme, "wss");
        assert_eq!(s.server.host, "secure.host");
        assert_eq!(s.server.port, snapcast_proto::DEFAULT_WSS_PORT);
        assert_eq!(s.server.server_certificate, Some(PathBuf::from("ca.pem")));
        assert_eq!(s.server.certificate, Some(PathBuf::from("client.pem")));
        assert_eq!(s.server.certificate_key, Some(PathBuf::from("client.key")));
        assert_eq!(s.server.key_password, Some("secret".into()));
    }

    #[test]
    fn cli_wss_server_cert_flag_without_path_keeps_default_trust_store() {
        let cli = Cli::parse_from(["snapclient-rs", "--server-cert", "wss://secure.host"]);
        let s = cli.into_settings().unwrap();
        assert_eq!(s.server.scheme, "wss");
        assert_eq!(s.server.server_certificate, None);
    }

    #[test]
    fn cli_rejects_incomplete_wss_client_cert_pair() {
        for args in [
            [
                "snapclient-rs",
                "--cert",
                "client.pem",
                "wss://secure.host:1788",
            ],
            [
                "snapclient-rs",
                "--cert-key",
                "client.key",
                "wss://secure.host:1788",
            ],
        ] {
            let err = Cli::try_parse_from(args)
                .unwrap()
                .into_settings()
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("both --cert and --cert-key are required"),
                "{err}"
            );
        }
    }

    #[test]
    fn cli_rejects_key_password_without_client_certificate_pair() {
        let err = Cli::try_parse_from([
            "snapclient-rs",
            "--key-password",
            "secret",
            "wss://secure.host:1788",
        ])
        .unwrap()
        .into_settings()
        .unwrap_err()
        .to_string();
        assert!(err.contains("--key-password requires both --cert and --cert-key"));
    }

    #[cfg(unix)]
    #[test]
    fn cli_daemon_priority_must_be_within_documented_range() {
        for arg in ["--daemon=-21", "--daemon=20"] {
            let cli = Cli::try_parse_from(["snapclient-rs", arg, "tcp://server:1704"]).unwrap();
            let err = cli.into_settings().unwrap_err();
            assert!(err.to_string().contains("invalid daemon priority"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn cli_daemon_preserves_the_url_and_accepts_priority_boundaries() {
        for (arg, priority) in [("--daemon", -3), ("--daemon=-20", -20), ("--daemon=19", 19)] {
            let settings = Cli::try_parse_from(["snapclient-rs", arg, "tcp://server:1800"])
                .unwrap()
                .into_settings()
                .unwrap();
            assert_eq!(settings.server.host, "server");
            assert_eq!(settings.server.port, 1800);
            assert_eq!(settings.daemon.unwrap().priority, Some(priority));
        }
    }

    #[cfg(unix)]
    #[test]
    fn cli_rejects_the_unsupported_daemon_user_override() {
        let err = Cli::try_parse_from(["snapclient-rs", "--daemon", "--user", "example"])
            .unwrap()
            .into_settings()
            .unwrap_err();
        assert!(err.to_string().contains("--user is not supported"));
    }
}

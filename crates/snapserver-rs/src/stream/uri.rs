//! Stream URI parser matching C++ `source=` config syntax.
//!
//! Format: `scheme:///path?key=value&key=value`
//! Examples:
//! - `pipe:///tmp/snapfifo?name=Radio&sampleformat=48000:16:2`
//! - `process:///usr/bin/mpd?name=MPD`
//! - `tcp://0.0.0.0:4953?name=TCP`
//! - `file:///path/to/file.wav?name=File`

use std::collections::HashMap;

use anyhow::{Context, Result, ensure};

/// Parsed stream URI.
#[derive(Debug, Clone)]
pub struct StreamUri {
    /// Scheme: pipe, file, process, tcp, alsa, librespot, airplay, meta, etc.
    pub scheme: String,
    /// Host (for tcp scheme).
    pub host: String,
    /// Port (for tcp scheme).
    pub port: u16,
    /// Path (for pipe, file, process schemes).
    pub path: String,
    /// Query parameters.
    pub query: HashMap<String, String>,
}

impl StreamUri {
    /// Parse a stream URI string.
    pub fn parse(uri: &str) -> Result<Self> {
        let uri = uri.trim().trim_matches(|c| c == '\'' || c == '"');

        let (scheme, rest) = uri
            .split_once("://")
            .with_context(|| format!("invalid stream URI: {uri}"))?;

        // Split path and query
        let (path_part, query_str) = rest.split_once('?').unwrap_or((rest, ""));

        // Parse query parameters
        let mut query = HashMap::new();
        for pair in query_str.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_k, raw_v) = pair
                .split_once('=')
                .with_context(|| format!("invalid query parameter '{pair}': expected key=value"))?;
            let k = url_decode(raw_k)?;
            ensure!(!k.is_empty(), "invalid query parameter '{pair}': empty key");
            let v = url_decode(raw_v)?;
            query.insert(k.to_string(), v);
        }

        // Parse host:port for tcp scheme
        let (host, port, path) = if scheme == "tcp" {
            let (host, port) = parse_tcp_endpoint(path_part)?;
            (host, port, String::new())
        } else {
            // For pipe/file/process: path starts after ://
            // Typically pipe:///tmp/snapfifo → path = /tmp/snapfifo
            let path = url_decode(path_part.strip_prefix("//").unwrap_or(path_part))?;
            (String::new(), 0, path)
        };

        Ok(Self {
            scheme: scheme.to_string(),
            host,
            port,
            path,
            query,
        })
    }

    /// Get a query parameter value.
    pub fn param(&self, key: &str) -> Option<&str> {
        self.query.get(key).map(|s| s.as_str())
    }
}

fn parse_tcp_endpoint(path_part: &str) -> Result<(String, u16)> {
    let endpoint = path_part.trim_start_matches('/');
    if let Some(stripped) = endpoint.strip_prefix('[') {
        let (host, tail) = stripped
            .split_once(']')
            .context("invalid TCP stream IPv6 endpoint, missing closing ']'")?;
        anyhow::ensure!(!host.is_empty(), "missing TCP stream host");
        let port = if tail.is_empty() {
            4953
        } else {
            let port_str = tail
                .strip_prefix(':')
                .with_context(|| format!("invalid TCP stream endpoint suffix: {tail}"))?;
            parse_port(port_str)?
        };
        return Ok((host.to_string(), port));
    }

    if endpoint.matches(':').count() == 1 {
        let (host, port_str) = endpoint
            .rsplit_once(':')
            .expect("counted exactly one ':' before splitting");
        anyhow::ensure!(!host.is_empty(), "missing TCP stream host");
        return Ok((host.to_string(), parse_port(port_str)?));
    }

    // No colons — plain hostname or IPv4
    if !endpoint.contains(':') {
        anyhow::ensure!(!endpoint.is_empty(), "missing TCP stream host");
        return Ok((endpoint.to_string(), 4953));
    }

    // Multiple colons without brackets — bare IPv6. Accept only if valid IPv6.
    // If the user intended a port, they must use bracket notation: [::1]:4953
    anyhow::ensure!(
        endpoint.parse::<std::net::Ipv6Addr>().is_ok(),
        "ambiguous IPv6 address with port — use bracket notation: tcp://[{endpoint}]:port"
    );
    Ok((endpoint.to_string(), 4953))
}

fn parse_port(port_str: &str) -> Result<u16> {
    anyhow::ensure!(!port_str.is_empty(), "missing TCP stream port");
    port_str
        .parse()
        .with_context(|| format!("invalid TCP stream port: {port_str}"))
}

fn url_decode(s: &str) -> Result<String> {
    let mut result = Vec::with_capacity(s.len());
    let mut chars = s.bytes();
    while let Some(b) = chars.next() {
        if b == b'%' {
            let hi = chars
                .next()
                .ok_or_else(|| anyhow::anyhow!("invalid percent-encoding: trailing '%'"))?;
            let lo = chars
                .next()
                .ok_or_else(|| anyhow::anyhow!("invalid percent-encoding: truncated escape"))?;
            ensure!(
                is_hex(hi) && is_hex(lo),
                "invalid percent-encoding: %{0}{1}",
                hi as char,
                lo as char
            );
            let val = hex_val(hi) * 16 + hex_val(lo);
            result.push(val);
        } else {
            result.push(b);
        }
    }
    String::from_utf8(result).context("invalid UTF-8 in percent-decoded value")
}

fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

fn is_hex(b: u8) -> bool {
    b.is_ascii_hexdigit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pipe_uri() {
        let u =
            StreamUri::parse("pipe:///tmp/snapfifo?name=Radio&sampleformat=48000:16:2").unwrap();
        assert_eq!(u.scheme, "pipe");
        assert_eq!(u.path, "/tmp/snapfifo");
        assert_eq!(u.param("name"), Some("Radio"));
        assert_eq!(u.param("sampleformat"), Some("48000:16:2"));
    }

    #[test]
    fn parse_tcp_uri() {
        let u = StreamUri::parse("tcp://0.0.0.0:4953?name=TCP").unwrap();
        assert_eq!(u.scheme, "tcp");
        assert_eq!(u.host, "0.0.0.0");
        assert_eq!(u.port, 4953);
        assert_eq!(u.param("name"), Some("TCP"));
    }

    #[test]
    fn parse_tcp_ipv6_uri() {
        let u = StreamUri::parse("tcp://[::1]:4953?name=TCP").unwrap();
        assert_eq!(u.scheme, "tcp");
        assert_eq!(u.host, "::1");
        assert_eq!(u.port, 4953);
    }

    #[test]
    fn parse_tcp_ipv6_uri_default_port() {
        let u = StreamUri::parse("tcp://::1?name=TCP").unwrap();
        assert_eq!(u.host, "::1");
        assert_eq!(u.port, 4953);
    }

    #[test]
    fn parse_tcp_ipv6_ambiguous_with_port_rejected() {
        // "::1:99999" is not a valid IPv6 address, so it's rejected as ambiguous
        let err = StreamUri::parse("tcp://::1:99999?name=TCP").unwrap_err();
        assert!(err.to_string().contains("bracket notation"));
    }

    #[test]
    fn parse_file_uri_with_spaces() {
        let u =
            StreamUri::parse("file:///home/user/Musik/Some%20wave%20file.wav?name=File").unwrap();
        assert_eq!(u.scheme, "file");
        assert_eq!(u.path, "/home/user/Musik/Some wave file.wav");
        assert_eq!(u.param("name"), Some("File"));
    }

    #[test]
    fn parse_process_uri() {
        let u =
            StreamUri::parse("process:///usr/bin/mpd?name=MPD&sampleformat=44100:16:2").unwrap();
        assert_eq!(u.scheme, "process");
        assert_eq!(u.path, "/usr/bin/mpd");
    }

    #[test]
    fn parse_tcp_uri_missing_host_is_rejected() {
        let err = StreamUri::parse("tcp://").unwrap_err();
        assert!(err.to_string().contains("missing TCP stream host"));
    }

    #[test]
    fn parse_rejects_invalid_percent_encoding() {
        let err = StreamUri::parse("file:///tmp/%ZZ.wav?name=File").unwrap_err();
        assert!(err.to_string().contains("invalid percent-encoding"));

        let err = StreamUri::parse("file:///tmp/a%.wav?name=File").unwrap_err();
        assert!(err.to_string().contains("invalid percent-encoding"));
    }

    #[test]
    fn duplicate_query_key_last_wins() {
        let u = StreamUri::parse("pipe:///tmp/snapfifo?name=First&name=Second").unwrap();
        assert_eq!(u.param("name"), Some("Second"));
    }

    #[test]
    fn parse_rejects_malformed_query_parameters() {
        let err = StreamUri::parse("pipe:///tmp/snapfifo?name").unwrap_err();
        assert!(err.to_string().contains("expected key=value"));
    }

    #[test]
    fn parse_decodes_utf8_percent_sequences() {
        let u = StreamUri::parse("file:///tmp/%C3%A4udio.wav?name=K%C3%BCche").unwrap();
        assert_eq!(u.path, "/tmp/äudio.wav");
        assert_eq!(u.param("name"), Some("Küche"));
    }

    #[test]
    fn parse_rejects_empty_query_key() {
        let err = StreamUri::parse("pipe:///tmp/snapfifo?=value").unwrap_err();
        assert!(err.to_string().contains("empty key"));
    }

    #[test]
    fn parse_decodes_percent_encoded_query_keys() {
        let u = StreamUri::parse("pipe:///tmp/snapfifo?na%6De=Radio").unwrap();
        assert_eq!(u.param("name"), Some("Radio"));
    }
}

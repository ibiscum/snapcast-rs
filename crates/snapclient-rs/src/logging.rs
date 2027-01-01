use anyhow::{Context, Result};
use std::borrow::Cow;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{EnvFilter, Registry};

fn normalized_level(level: &str) -> Cow<'_, str> {
    if level.eq_ignore_ascii_case("fatal") {
        Cow::Borrowed("error")
    } else if level.eq_ignore_ascii_case("warning") {
        Cow::Borrowed("warn")
    } else if level.eq_ignore_ascii_case("notice") {
        Cow::Borrowed("info")
    } else if level.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(level.to_ascii_lowercase())
    } else {
        Cow::Borrowed(level)
    }
}

fn normalize_tag(tag: &str) -> &str {
    let key_storage;
    let key = if tag.bytes().any(|b| b.is_ascii_uppercase()) {
        key_storage = tag.to_ascii_lowercase();
        key_storage.as_str()
    } else {
        tag
    };

    match key {
        "stream" | "stats" | "latency" => "snapcast_client::stream",
        "controller" => "snapcast_client::controller",
        "connection" => "snapcast_client::connection",
        "timeprovider" | "time_provider" => "snapcast_client::time_provider",
        "player" | "coreaudioplayer" | "alsaplayer" | "pulseplayer" => "snapclient_rs::player",
        "flac" | "flacdecoder" => "snapcast_client::decoder::flac",
        "opus" | "opusdecoder" => "snapcast_client::decoder::opus",
        "ogg" | "oggdecoder" => "snapcast_client::decoder::vorbis",
        _ => tag,
    }
}

fn convert_filter(filter: &str) -> Result<String> {
    let mut directives = String::new();
    for part in filter
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (tag, level) = part
            .rsplit_once(':')
            .map_or(("*", part), |(tag, level)| (tag.trim(), level.trim()));
        anyhow::ensure!(!tag.is_empty(), "invalid empty log tag in '{part}'");

        let level = normalized_level(level);
        level
            .parse::<LevelFilter>()
            .with_context(|| format!("invalid log level for tag '{tag}': {level}"))?;

        if !directives.is_empty() {
            directives.push(',');
        }
        if tag == "*" {
            directives.push_str(&level);
        } else {
            directives.push_str(normalize_tag(tag));
            directives.push('=');
            directives.push_str(&level);
        }
    }
    Ok(directives)
}

fn env_filter(cli_filter: &str) -> Result<EnvFilter> {
    match std::env::var("RUST_LOG") {
        Ok(value) if !value.trim().is_empty() => {
            EnvFilter::try_new(value.trim()).context("invalid RUST_LOG filter")
        }
        Ok(_) | Err(std::env::VarError::NotPresent) => {
            let fallback = if cli_filter.trim().is_empty() {
                "info".to_string()
            } else {
                convert_filter(cli_filter)?
            };
            EnvFilter::try_new(fallback).context("invalid log filter")
        }
        Err(error) => Err(error).context("could not read RUST_LOG"),
    }
}

pub(crate) fn init_logging(cli_filter: &str) -> Result<()> {
    tracing_log::LogTracer::init().context("failed to install log compatibility bridge")?;
    let filter = env_filter(cli_filter)?;
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .without_time()
        .with_ansi(false);
    let subscriber = Registry::default().with(filter);

    match tracing_journald::layer() {
        Ok(layer) => subscriber
            .with(layer)
            .try_init()
            .context("failed to initialize journald tracing subscriber"),
        Err(_) => subscriber
            .with(fmt_layer)
            .try_init()
            .context("failed to initialize fallback tracing subscriber"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_default_filter() {
        assert_eq!(convert_filter("*:info").unwrap(), "info");
    }

    #[test]
    fn convert_multi_filter() {
        let result = convert_filter("*:info,Stream:debug").unwrap();
        assert_eq!(result, "info,snapcast_client::stream=debug");
    }

    #[test]
    fn convert_warning_to_warn() {
        assert_eq!(convert_filter("*:warning").unwrap(), "warn");
    }

    #[test]
    fn convert_fatal_to_error() {
        assert_eq!(convert_filter("*:fatal").unwrap(), "error");
    }

    #[test]
    fn convert_notice_to_info() {
        assert_eq!(convert_filter("*:notice").unwrap(), "info");
    }

    #[test]
    fn convert_controller_tag() {
        let result = convert_filter("Controller:trace").unwrap();
        assert_eq!(result, "snapcast_client::controller=trace");
    }

    #[test]
    fn convert_filter_trims_whitespace() {
        let result = convert_filter(" *:warning, Stream:debug ").unwrap();
        assert_eq!(result, "warn,snapcast_client::stream=debug");
    }

    #[test]
    fn convert_player_tag_targets_snapclient_player_module() {
        let result = convert_filter("Player:debug").unwrap();
        assert_eq!(result, "snapclient_rs::player=debug");
    }

    #[test]
    fn convert_unknown_tag_passthrough() {
        let result = convert_filter("my_mod:INFO").unwrap();
        assert_eq!(result, "my_mod=info");
    }

    #[test]
    fn convert_unknown_tag_preserves_tag_casing() {
        let result = convert_filter("My_Mod:INFO").unwrap();
        assert_eq!(result, "My_Mod=info");
    }

    #[test]
    fn convert_explicit_module_path_preserves_exact_target_name() {
        let result = convert_filter("Snapcast_Client::Stream:DEBUG").unwrap();
        assert_eq!(result, "Snapcast_Client::Stream=debug");
    }

    #[test]
    fn convert_single_level_shorthand_applies_to_all_targets() {
        assert_eq!(convert_filter("info").unwrap(), "info");
        assert_eq!(convert_filter("WARNING").unwrap(), "warn");
    }

    #[test]
    fn convert_filter_rejects_empty_log_tag() {
        let err = convert_filter(":info").unwrap_err().to_string();
        assert!(err.contains("invalid empty log tag"));
    }
}

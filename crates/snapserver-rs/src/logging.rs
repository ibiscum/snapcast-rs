use anyhow::{Context, Result};
use tracing_subscriber::prelude::*;
use tracing_subscriber::{EnvFilter, Registry};

fn env_filter(cli_filter: &str) -> Result<EnvFilter> {
    match std::env::var("RUST_LOG") {
        Ok(value) if !value.trim().is_empty() => {
            EnvFilter::try_new(value.trim()).context("invalid RUST_LOG filter")
        }
        Ok(_) | Err(std::env::VarError::NotPresent) => {
            let fallback = if cli_filter.trim().is_empty() {
                "info"
            } else {
                cli_filter.trim()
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

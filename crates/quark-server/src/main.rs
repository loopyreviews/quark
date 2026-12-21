//! `quark-server`: reads the configuration and runs the control plane.

use std::io::IsTerminal as _;
use std::process::ExitCode;

use quark_server::Config;
use quark_server::config::LogFormat;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    let config = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("quark-server: {e}");
            return ExitCode::from(2);
        }
    };
    // kube-client warns on every 404 it cannot parse, and a cluster without the metrics API
    // answers 404 to the nodes controller's every pass; Quark already treats that as "no live
    // metrics", so the default keeps the client's own warnings out.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,kube_client::client=error"));
    match config.log_format {
        // Colour only for a person at a terminal; logs collected from a pipe stay plain text.
        LogFormat::Text => tracing_subscriber::fmt()
            .with_ansi(std::io::stdout().is_terminal())
            .with_env_filter(filter)
            .init(),
        LogFormat::Json => tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init(),
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("quark-server: cannot start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(quark_server::run(config)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

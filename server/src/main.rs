//! `firekeeper-server`: run the Firekeeper server.
//!
//! Settings come from command-line flags, then environment variables, then
//! an optional TOML file (`--config`), then defaults:
//!
//! ```toml
//! bind = "0.0.0.0:8710"
//! data_dir = "/data"
//! public_url = "https://saves.example.com"   # used to print the setup link
//! insecure_local = false
//! log_format = "text"                        # or "json"
//! ```

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;

/// Run the Firekeeper server.
#[derive(Debug, Parser)]
#[command(name = "firekeeper-server", version, about)]
struct Args {
    /// TOML config file.
    #[arg(long, env = "FIREKEEPER_CONFIG", value_name = "FILE")]
    config: Option<PathBuf>,
    /// Address to listen on (default 0.0.0.0:8710).
    #[arg(long, env = "FIREKEEPER_BIND", value_name = "ADDR")]
    bind: Option<SocketAddr>,
    /// Folder for the database and blobs (default ./data).
    #[arg(long, env = "FIREKEEPER_DATA_DIR", value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Public URL, used to print the setup link.
    #[arg(long, env = "FIREKEEPER_PUBLIC_URL", value_name = "URL")]
    public_url: Option<String>,
    /// Allow setup, login and pairing over plain HTTP. For LAN testing only.
    #[arg(long, env = "FIREKEEPER_INSECURE_LOCAL")]
    insecure_local: bool,
    /// Log format: text or json (default text).
    #[arg(long, env = "FIREKEEPER_LOG_FORMAT", value_name = "FORMAT")]
    log_format: Option<LogFormat>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
enum LogFormat {
    #[default]
    Text,
    Json,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    bind: Option<SocketAddr>,
    data_dir: Option<PathBuf>,
    public_url: Option<String>,
    #[serde(default)]
    insecure_local: bool,
    log_format: Option<LogFormat>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let file = match &args.config {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?
        }
        None => FileConfig::default(),
    };
    let bind = args
        .bind
        .or(file.bind)
        .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 8710)));
    let data_dir = args
        .data_dir
        .or(file.data_dir)
        .unwrap_or_else(|| PathBuf::from("data"));
    let insecure_local = args.insecure_local || file.insecure_local;
    let public_url = args
        .public_url
        .or(file.public_url)
        .unwrap_or_else(|| format!("http://{bind}"));

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    match args.log_format.or(file.log_format).unwrap_or_default() {
        LogFormat::Text => tracing_subscriber::fmt().with_env_filter(filter).init(),
        LogFormat::Json => tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init(),
    }

    let server = firekeeper_server::open(&data_dir, insecure_local).await?;
    if let Some(token) = &server.setup_token {
        tracing::warn!(
            "no owner yet: open {}/setup?token={token} to set the owner password (works once)",
            public_url.trim_end_matches('/')
        );
    }
    if insecure_local {
        tracing::warn!("--insecure-local: setup, login and pairing are allowed over plain HTTP");
    }
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("cannot listen on {bind}"))?;
    tracing::info!(%bind, data_dir = %data_dir.display(), "firekeeper-server started");
    axum::serve(listener, server.router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

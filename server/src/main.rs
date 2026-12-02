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
//! maintenance_interval_hours = 24            # retention and blob cleanup
//! blob_grace_minutes = 60                    # unused blobs younger than this stay
//!
//! [retention]
//! keep_last = 20                             # versions always kept per game
//! keep_daily_days = 30                       # plus the newest of each day
//! ```

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use firekeeper_saves::retention::RetentionPolicy;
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
    /// Check that a server on the configured port answers its health
    /// endpoint, then exit (0 healthy, 1 not). For container health checks.
    #[arg(long)]
    healthcheck: bool,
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
    maintenance_interval_hours: Option<u64>,
    blob_grace_minutes: Option<u64>,
    #[serde(default)]
    retention: RetentionConfig,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetentionConfig {
    keep_last: Option<usize>,
    keep_daily_days: Option<u32>,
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
    if args.healthcheck {
        return healthcheck(bind);
    }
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

    let interval_hours = file.maintenance_interval_hours.unwrap_or(24);
    anyhow::ensure!(
        interval_hours > 0,
        "maintenance_interval_hours must be at least 1"
    );
    let defaults = RetentionPolicy::default();
    let policy = RetentionPolicy {
        keep_last: file.retention.keep_last.unwrap_or(defaults.keep_last),
        keep_daily_days: file
            .retention
            .keep_daily_days
            .unwrap_or(defaults.keep_daily_days),
    };
    let options = firekeeper_server::Options {
        insecure_local,
        blob_grace: Duration::from_secs(file.blob_grace_minutes.unwrap_or(60) * 60),
    };
    let server = firekeeper_server::open_with(&data_dir, &options).await?;
    firekeeper_server::maintenance::spawn(
        server.storage.clone(),
        policy,
        Duration::from_secs(60),
        Duration::from_secs(interval_hours * 3600),
    );
    tracing::info!(
        keep_last = policy.keep_last,
        keep_daily_days = policy.keep_daily_days,
        interval_hours,
        "maintenance scheduled"
    );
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

/// Sends `GET /api/v1/health` to the server on this machine and fails
/// unless it answers 200. Uses a plain socket so the image needs no curl.
fn healthcheck(bind: SocketAddr) -> Result<()> {
    use std::io::{Read, Write};
    let target = SocketAddr::from(([127, 0, 0, 1], bind.port()));
    let mut stream = std::net::TcpStream::connect_timeout(&target, Duration::from_secs(3))
        .with_context(|| format!("cannot connect to {target}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"GET /api/v1/health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let status = response.lines().next().unwrap_or_default();
    anyhow::ensure!(status.contains(" 200 "), "unhealthy: {status:?}");
    println!("healthy");
    Ok(())
}

//! `config.toml`: the CLI's settings.
//!
//! ```toml
//! [storage]
//! backend = "local"                 # "local" (default) or "server"
//! path = "/path/to/storage"         # local only; default: <data>/storage
//! url = "https://saves.example.com" # server only; set by `firekeeper pair`
//! token_file = "/home/deck/.config/firekeeper/token.json"
//!                                   # server only; default: the OS keychain
//!
//! [recovery]
//! path = "/path/to/recovery"        # default: <data>/recovery
//! keep_last = 10                    # recovery folders kept per game …
//! max_age_days = 30                 # … plus every folder younger than this
//!
//! [retention]
//! keep_last = 20                    # versions always kept per game …
//! keep_daily_days = 30              # … plus the newest of each day for this long
//! ```
//!
//! A missing file means all defaults. Unknown keys are an error, so typos
//! are caught.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use firekeeper_saves::retention::{RecoveryPolicy, RetentionPolicy};
use serde::Deserialize;

use crate::locations::Locations;

/// Settings from `config.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where versions and blobs are stored.
    #[serde(default)]
    pub storage: StorageConfig,
    /// Where restores keep copies of the files they replace.
    #[serde(default)]
    pub recovery: RecoveryConfig,
    /// How many versions `prune` keeps.
    #[serde(default)]
    pub retention: RetentionConfig,
}

/// Which storage backend to use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    /// A local folder.
    #[default]
    Local,
    /// A Firekeeper server; the device token is in the OS keychain.
    Server,
}

/// `[storage]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageConfig {
    /// The backend.
    #[serde(default)]
    pub backend: StorageKind,
    /// Folder for the local backend.
    pub path: Option<PathBuf>,
    /// Address of the server, for the server backend.
    pub url: Option<String>,
    /// Keep the device token in this file instead of the OS keychain, for
    /// devices without a usable keychain. Must be an absolute path.
    pub token_file: Option<PathBuf>,
}

/// `[recovery]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryConfig {
    /// Folder holding recovery folders.
    pub path: Option<PathBuf>,
    /// Recovery folders kept per game (default 10).
    pub keep_last: Option<usize>,
    /// Recovery folders younger than this are kept (default 30).
    pub max_age_days: Option<u32>,
}

/// `[retention]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionConfig {
    /// Versions always kept per game (default 20).
    pub keep_last: Option<usize>,
    /// The newest version of each day is kept for this many days (default 30).
    pub keep_daily_days: Option<u32>,
}

impl Config {
    /// Reads `path`, or returns the defaults if it does not exist.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    /// `[storage] token_file`, checked to be absolute.
    pub fn token_file(&self) -> Result<Option<&Path>> {
        match self.storage.token_file.as_deref() {
            Some(path) if !path.is_absolute() => anyhow::bail!(
                "[storage] token_file must be an absolute path, not {}",
                path.display()
            ),
            other => Ok(other),
        }
    }

    /// The local storage folder.
    pub fn storage_path(&self, locations: &Locations) -> PathBuf {
        self.storage
            .path
            .clone()
            .unwrap_or_else(|| locations.data_dir.join("storage"))
    }

    /// The version retention policy.
    pub fn retention_policy(&self) -> RetentionPolicy {
        let default = RetentionPolicy::default();
        RetentionPolicy {
            keep_last: self.retention.keep_last.unwrap_or(default.keep_last),
            keep_daily_days: self
                .retention
                .keep_daily_days
                .unwrap_or(default.keep_daily_days),
        }
    }

    /// The recovery folder policy.
    pub fn recovery_policy(&self) -> RecoveryPolicy {
        let default = RecoveryPolicy::default();
        RecoveryPolicy {
            keep_last: self.recovery.keep_last.unwrap_or(default.keep_last),
            max_age_days: self.recovery.max_age_days.unwrap_or(default.max_age_days),
        }
    }

    /// The folder holding recovery folders.
    pub fn recovery_path(&self, locations: &Locations) -> PathBuf {
        self.recovery
            .path
            .clone()
            .unwrap_or_else(|| locations.data_dir.join("recovery"))
    }
}

/// What [`point_at_server`] did to `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigUpdate {
    /// The file already uses this server.
    Unchanged,
    /// A `[storage]` section was written (new file, or appended to a file
    /// that had none).
    Written,
    /// The file has its own `[storage]` section, which is left alone so
    /// its comments and layout survive; these lines must be set by hand.
    ByHand(String),
}

/// The `[storage]` section for the server at `url`, with the token in
/// `token_file` if given.
pub fn server_section(url: &str, token_file: Option<&Path>) -> String {
    let url = toml::Value::String(url.to_owned());
    let mut section = format!("[storage]\nbackend = \"server\"\nurl = {url}\n");
    if let Some(file) = token_file {
        let file = toml::Value::String(file.to_string_lossy().into_owned());
        section.push_str(&format!("token_file = {file}\n"));
    }
    section
}

/// Makes `config.toml` at `path` use the server at `url`, without
/// rewriting anything the user wrote: a missing file is created, a file
/// without a `[storage]` section gets one appended, and anything else is
/// reported as [`ConfigUpdate::ByHand`].
pub fn point_at_server(
    path: &Path,
    url: &str,
    token_file: Option<&Path>,
    dry_run: bool,
) -> Result<ConfigUpdate> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", path.display())),
    };
    let section = server_section(url, token_file);
    let new_text = match &text {
        None => section,
        Some(text) => {
            let config: Config =
                toml::from_str(text).with_context(|| format!("invalid {}", path.display()))?;
            if config.storage.backend == StorageKind::Server
                && config.storage.url.as_deref() == Some(url)
                && config.storage.token_file.as_deref() == token_file
            {
                return Ok(ConfigUpdate::Unchanged);
            }
            let table: toml::Table =
                toml::from_str(text).with_context(|| format!("invalid {}", path.display()))?;
            if table.contains_key("storage") {
                return Ok(ConfigUpdate::ByHand(section));
            }
            let mut joined = text.clone();
            if !joined.is_empty() && !joined.ends_with('\n') {
                joined.push('\n');
            }
            if !joined.is_empty() {
                joined.push('\n');
            }
            joined.push_str(&section);
            joined
        }
    };
    if !dry_run {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        std::fs::write(path, new_text)
            .with_context(|| format!("cannot write {}", path.display()))?;
    }
    Ok(ConfigUpdate::Written)
}

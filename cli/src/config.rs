//! `config.toml`: the CLI's settings.
//!
//! ```toml
//! [storage]
//! backend = "local"                 # the only backend so far
//! path = "/path/to/storage"         # default: <data>/storage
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

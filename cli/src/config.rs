//! `config.toml`: the CLI's settings.
//!
//! ```toml
//! [storage]
//! backend = "local"                 # the only backend so far
//! path = "/path/to/storage"         # default: <data>/storage
//!
//! [recovery]
//! path = "/path/to/recovery"        # default: <data>/recovery
//! ```
//!
//! A missing file means all defaults. Unknown keys are an error, so typos
//! are caught.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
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

    /// The folder holding recovery folders.
    pub fn recovery_path(&self, locations: &Locations) -> PathBuf {
        self.recovery
            .path
            .clone()
            .unwrap_or_else(|| locations.data_dir.join("recovery"))
    }
}

//! Where the CLI keeps its files.

use std::path::PathBuf;

use anyhow::{Context, Result};

/// The CLI's files and folders.
#[derive(Debug, Clone)]
pub struct Locations {
    /// `config.toml`.
    pub config_file: PathBuf,
    /// `library.json`.
    pub library_file: PathBuf,
    /// App data: the default storage and recovery folders live here.
    pub data_dir: PathBuf,
    /// Downloaded data that can be fetched again (the manifest).
    pub cache_dir: PathBuf,
}

impl Locations {
    /// The standard per-user folders, or everything under `home` if given
    /// (from `--home` or `FIREKEEPER_HOME`).
    pub fn new(home: Option<PathBuf>) -> Result<Self> {
        if let Some(home) = home {
            let home = std::path::absolute(&home)
                .with_context(|| format!("invalid --home {}", home.display()))?;
            return Ok(Self {
                config_file: home.join("config.toml"),
                library_file: home.join("data").join("library.json"),
                data_dir: home.join("data"),
                cache_dir: home.join("cache"),
            });
        }
        let config = dirs::config_dir().context("no config folder on this system")?;
        let data = dirs::data_dir().context("no data folder on this system")?;
        let cache = dirs::cache_dir().context("no cache folder on this system")?;
        let data_dir = data.join("firekeeper");
        Ok(Self {
            config_file: config.join("firekeeper").join("config.toml"),
            library_file: data_dir.join("library.json"),
            data_dir,
            cache_dir: cache.join("firekeeper"),
        })
    }
}

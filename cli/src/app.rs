//! What every command needs: locations, config, library, storage.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use firekeeper_core::{
    DeviceDirs, PathContext, RunnerConfig, SaveVersion, StorageBackend, VersionId,
};
use firekeeper_storage_local::LocalStorage;
use firekeeper_storage_server::ServerStorage;

use crate::config::{Config, StorageKind};
use crate::library::{Library, LibraryGame, short_id};
use crate::locations::Locations;
use crate::tokens::TokenPlace;

/// Shared state for one CLI run.
pub struct App {
    pub locations: Locations,
    pub config: Config,
    pub library: Library,
}

impl App {
    /// Loads config and library.
    pub fn load(home: Option<PathBuf>) -> Result<Self> {
        let locations = Locations::new(home)?;
        let config = Config::load(&locations.config_file)?;
        let library = Library::open(&locations.library_file)?;
        Ok(Self {
            locations,
            config,
            library,
        })
    }

    /// Opens the configured storage backend.
    pub fn storage(&self) -> Result<Box<dyn StorageBackend>> {
        if let Some(server) = self.server()? {
            return Ok(Box::new(server));
        }
        let path = self.config.storage_path(&self.locations);
        let storage = LocalStorage::open(&path)
            .with_context(|| format!("cannot open storage at {}", path.display()))?;
        Ok(Box::new(storage))
    }

    /// The server client, when the server backend is configured (for what
    /// only a server has, such as soft locks).
    pub fn server(&self) -> Result<Option<ServerStorage>> {
        if self.config.storage.backend != StorageKind::Server {
            return Ok(None);
        }
        let Some(url) = self.config.storage.url.as_deref() else {
            bail!(
                "config.toml sets backend = \"server\" but no url; pair with \
                 `firekeeper pair <server url> <code>`"
            );
        };
        let place = TokenPlace::choose(self.config.token_file()?);
        place.announce();
        let token = place.store().load(url).with_context(|| {
            format!("cannot read this device's token from {}", place.describe())
        })?;
        let Some(token) = token else {
            bail!(
                "this device is not paired with {url}; ask the server owner for a \
                 pairing code and run `firekeeper pair {url} <code>`"
            );
        };
        Ok(Some(ServerStorage::new(url, token)?))
    }

    /// The folder holding recovery folders.
    pub fn recovery_root(&self) -> PathBuf {
        self.config.recovery_path(&self.locations)
    }
}

/// Placeholder values for a game on this device.
pub fn path_context(game: &LibraryGame) -> Result<PathContext> {
    let dirs = DeviceDirs::detect().context("cannot find this user's folders")?;
    Ok(PathContext::for_game(
        &dirs,
        game.root.as_deref(),
        &game.runner,
    ))
}

/// Whether Windows naming rules apply to a game's files on this device.
pub fn windows_names(game: &LibraryGame) -> bool {
    cfg!(windows) || !matches!(game.runner, RunnerConfig::Native)
}

/// Finds a version by full ID or short ID (the end of the ID).
pub fn find_version<'a>(versions: &'a [SaveVersion], query: &str) -> Result<&'a SaveVersion> {
    let query = query.to_ascii_lowercase();
    let matches: Vec<&SaveVersion> = versions
        .iter()
        .filter(|v| {
            let id = v.id.to_string();
            id == query || (query.len() >= 4 && id.ends_with(&query))
        })
        .collect();
    match matches.as_slice() {
        [only] => Ok(only),
        [] => anyhow::bail!("no version matches {query:?}; see `firekeeper history <game>`"),
        _ => anyhow::bail!("{query:?} matches several versions; use more characters"),
    }
}

/// Formats a version ID for display.
pub fn short_version(id: VersionId) -> String {
    short_id(&id.to_string()).to_owned()
}

/// Makes a path absolute without resolving symlinks.
pub fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).with_context(|| format!("invalid path {}", path.display()))
}

/// A byte count for people.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

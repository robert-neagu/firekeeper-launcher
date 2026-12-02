//! The game library (`library.json`).
//!
//! This is the only module that reads or writes the library file, so moving
//! to SQLite later changes this file alone.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use firekeeper_core::{DeviceId, Game, GameId, RunnerConfig, VersionId};
use serde::{Deserialize, Serialize};

const FORMAT: u32 = 1;

/// One game in the library, with this device's install details.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryGame {
    /// The game, shared by every device.
    pub game: Game,
    /// Install folder on this device (resolves `<root>`).
    #[serde(default)]
    pub root: Option<PathBuf>,
    /// Executable on this device, started by `firekeeper launch`.
    #[serde(default)]
    pub executable: Option<PathBuf>,
    /// How the game runs on this device.
    pub runner: RunnerConfig,
    /// The version this device last backed up or restored.
    #[serde(default)]
    pub last_synced: Option<VersionId>,
    /// A digest of the save files as Firekeeper last left them (after a
    /// backup, restore, undo or game session). Save files that differ from
    /// it, and from `last_synced`, were changed outside Firekeeper: a
    /// pending save. `None` until Firekeeper first touches the game.
    #[serde(default)]
    pub local_state: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct LibraryData {
    format: u32,
    device: DeviceId,
    games: Vec<LibraryGame>,
}

/// The library, loaded from its file.
#[derive(Debug)]
pub struct Library {
    path: PathBuf,
    data: LibraryData,
}

impl Library {
    /// Loads the library, or starts an empty one (with a new device ID) if
    /// the file does not exist yet. Nothing is written until [`Self::save`].
    pub fn open(path: &Path) -> Result<Self> {
        let data = match std::fs::read(path) {
            Ok(bytes) => {
                let data: LibraryData = serde_json::from_slice(&bytes)
                    .with_context(|| format!("invalid library file {}", path.display()))?;
                if data.format != FORMAT {
                    bail!(
                        "{} has format {}, but this version reads format {FORMAT}",
                        path.display(),
                        data.format
                    );
                }
                data
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => LibraryData {
                format: FORMAT,
                device: DeviceId::generate(),
                games: Vec::new(),
            },
            Err(err) => {
                return Err(err).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            data,
        })
    }

    /// Writes the library through a temporary file and a rename.
    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let json = serde_json::to_vec_pretty(&self.data)?;
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, json).with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("cannot write {}", self.path.display()))?;
        Ok(())
    }

    /// This device's ID.
    pub fn device(&self) -> DeviceId {
        self.data.device
    }

    /// Replaces this device's ID, such as with the one a server gave it
    /// when pairing, so its versions show as "this device".
    pub fn set_device(&mut self, device: DeviceId) {
        self.data.device = device;
    }

    /// Every game, in the order added.
    pub fn games(&self) -> &[LibraryGame] {
        &self.data.games
    }

    /// Adds a game. Fails if its ID or title is already in the library.
    pub fn add(&mut self, game: LibraryGame) -> Result<()> {
        if let Some(existing) = self.data.games.iter().find(|g| {
            g.game.id == game.game.id || g.game.title.eq_ignore_ascii_case(&game.game.title)
        }) {
            bail!(
                "{:?} is already in the library ({})",
                existing.game.title,
                short_id(&existing.game.id.to_string())
            );
        }
        self.data.games.push(game);
        Ok(())
    }

    /// Removes a game and returns it.
    pub fn remove(&mut self, id: GameId) -> Option<LibraryGame> {
        let index = self.data.games.iter().position(|g| g.game.id == id)?;
        Some(self.data.games.remove(index))
    }

    /// Finds a game by full ID, short ID (the end of the ID, at least four
    /// characters) or title (ignoring case).
    pub fn find(&self, query: &str) -> Result<&LibraryGame> {
        let index = self.find_index(query)?;
        Ok(&self.data.games[index])
    }

    /// Like [`Self::find`], for changing the game.
    pub fn find_mut(&mut self, query: &str) -> Result<&mut LibraryGame> {
        let index = self.find_index(query)?;
        Ok(&mut self.data.games[index])
    }

    fn find_index(&self, query: &str) -> Result<usize> {
        let games = &self.data.games;
        let by = |pred: &dyn Fn(&LibraryGame) -> bool| -> Vec<usize> {
            games
                .iter()
                .enumerate()
                .filter(|(_, g)| pred(g))
                .map(|(i, _)| i)
                .collect()
        };
        let exact = by(&|g| g.game.id.to_string() == query);
        let title = by(&|g| g.game.title.eq_ignore_ascii_case(query));
        let short = if query.len() >= 4 {
            by(&|g| g.game.id.to_string().ends_with(&query.to_ascii_lowercase()))
        } else {
            Vec::new()
        };
        for matches in [exact, title, short] {
            match matches.as_slice() {
                [] => continue,
                [only] => return Ok(*only),
                many => {
                    let names: Vec<_> = many
                        .iter()
                        .map(|i| {
                            format!(
                                "{} ({})",
                                games[*i].game.title,
                                short_id(&games[*i].game.id.to_string())
                            )
                        })
                        .collect();
                    bail!("{query:?} matches several games: {}", names.join(", "));
                }
            }
        }
        bail!("no game matches {query:?}; see `firekeeper game list`")
    }
}

/// The short form of an ID: its last eight characters. UUIDv7 starts with
/// a timestamp, so the start is shared by IDs made close together.
pub fn short_id(id: &str) -> &str {
    &id[id.len().saturating_sub(8)..]
}

//! Pending saves: save files changed outside Firekeeper, waiting for the
//! user to decide what happens to them.
//!
//! A game's save files are *pending* when they differ both from the
//! version this device last synced and from how Firekeeper last left them
//! ([`LibraryGame::local_state`]): someone played without Firekeeper, or
//! copied files in by hand. A conflict found when launching (both this PC
//! and the server changed) is recorded the same way.
//!
//! The user picks one of:
//!
//! - **overwrite cloud**: back up this PC's files on top of the latest
//!   backup;
//! - **overwrite local**: restore the latest backup (this PC's files go to
//!   a recovery folder first);
//! - **keep both**: nothing is lost and nothing is decided. If the server
//!   has nothing newer, this PC's files are backed up on top and the
//!   previous backup is pinned. Otherwise the latest backup is restored and
//!   this PC's files are kept aside in `pending/` (never pruned) until the
//!   user decides; the save stays pending.
//!
//! Cancel leaves everything as it is. Launching with a pending save asks
//! first; without a terminal it applies keep both ("playing anyway").
//!
//! Pending saves are kept in `pending.json` in the data folder.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use firekeeper_core::{FileEntry, GameId, Timestamp, VersionId};
use firekeeper_saves::snapshot::{ScanOptions, scan};
use serde::{Deserialize, Serialize};

use crate::app::path_context;
use crate::library::LibraryGame;

const FORMAT: u32 = 1;

/// One pending save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSave {
    /// The game.
    pub game: GameId,
    /// When it was noticed.
    pub detected_at: Timestamp,
    /// The version this device had synced when it was noticed.
    pub base: Option<VersionId>,
    /// Where this PC's files were kept aside by "keep both", if they were.
    #[serde(default)]
    pub kept: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PendingData {
    format: u32,
    saves: Vec<PendingSave>,
}

/// The pending saves, loaded from their file.
#[derive(Debug)]
pub struct PendingStore {
    path: PathBuf,
    data: PendingData,
}

impl PendingStore {
    /// Loads `pending.json` from `data_dir` (empty if it does not exist).
    pub fn open(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("pending.json");
        let data = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid {}", path.display()))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => PendingData {
                format: FORMAT,
                saves: Vec::new(),
            },
            Err(err) => return Err(err).with_context(|| format!("cannot read {}", path.display())),
        };
        Ok(Self { path, data })
    }

    /// Writes the file through a temporary file and a rename.
    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.data)?)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("cannot write {}", self.path.display()))
    }

    /// Every pending save.
    pub fn all(&self) -> &[PendingSave] {
        &self.data.saves
    }

    /// The pending save of `game`, if any.
    pub fn get(&self, game: GameId) -> Option<&PendingSave> {
        self.data.saves.iter().find(|p| p.game == game)
    }

    /// Records a pending save for `game` unless one exists. Returns whether
    /// it was new.
    pub fn record(&mut self, game: GameId, base: Option<VersionId>) -> bool {
        if self.get(game).is_some() {
            return false;
        }
        self.data.saves.push(PendingSave {
            game,
            detected_at: Timestamp::now(),
            base,
            kept: None,
        });
        true
    }

    /// Notes where keep both put this PC's files.
    pub fn set_kept(&mut self, game: GameId, folder: PathBuf) {
        if let Some(pending) = self.data.saves.iter_mut().find(|p| p.game == game) {
            pending.kept = Some(folder);
        }
    }

    /// Removes `game`'s pending save and returns it.
    pub fn remove(&mut self, game: GameId) -> Option<PendingSave> {
        let index = self.data.saves.iter().position(|p| p.game == game)?;
        Some(self.data.saves.remove(index))
    }
}

/// The folder holding files kept aside by keep both.
pub fn kept_root(data_dir: &Path) -> PathBuf {
    data_dir.join("pending")
}

/// A digest of a file list: which files, with which contents.
pub fn digest(files: &[FileEntry]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .map(|f| format!("{}\u{0}{}\u{0}{}", f.root, f.path.as_str(), f.hash))
        .collect();
    lines.sort();
    blake3::hash(lines.join("\n").as_bytes())
        .to_hex()
        .to_string()
}

/// The current save files of `game`, or `None` without save locations.
pub fn current_files(game: &LibraryGame) -> Result<Option<Vec<FileEntry>>> {
    let Some(spec) = &game.game.save_spec else {
        return Ok(None);
    };
    let ctx = path_context(game)?;
    Ok(Some(
        scan(spec, &ctx, &ScanOptions::default())?.snapshot.files,
    ))
}

/// Whether `current` was changed outside Firekeeper: it differs from how
/// Firekeeper last left it (`local_state`) and from `synced`, the files of
/// the version this device last synced. Unknown (`None`) `local_state`
/// means no.
pub fn changed_outside(game: &LibraryGame, current: &[FileEntry], synced: &[FileEntry]) -> bool {
    let now = digest(current);
    match &game.local_state {
        None => false,
        Some(seen) if *seen == now => false,
        Some(_) => now != digest(synced),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use firekeeper_core::{Hash, PathTemplate, RelPath};

    fn entry(path: &str, contents: &[u8]) -> FileEntry {
        FileEntry {
            root: PathTemplate::new("<root>/saves"),
            path: RelPath::new(path).unwrap(),
            size: contents.len() as u64,
            hash: Hash::from_bytes(*blake3::hash(contents).as_bytes()),
            mtime: Timestamp::now(),
        }
    }

    #[test]
    fn digest_ignores_order_and_times() {
        let a = [entry("a.sav", b"1"), entry("b.sav", b"2")];
        let b = [entry("b.sav", b"2"), entry("a.sav", b"1")];
        assert_eq!(digest(&a), digest(&b));
        assert_ne!(digest(&a), digest(&[entry("a.sav", b"1")]));
        assert_ne!(
            digest(&a),
            digest(&[entry("a.sav", b"1"), entry("b.sav", b"3")])
        );
    }

    #[test]
    fn store_records_once_and_survives_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameId::generate();
        let mut store = PendingStore::open(dir.path()).unwrap();
        assert!(store.record(game, None));
        assert!(!store.record(game, None));
        store.set_kept(game, dir.path().join("kept"));
        store.save().unwrap();
        let store = PendingStore::open(dir.path()).unwrap();
        assert_eq!(store.get(game).unwrap().kept, Some(dir.path().join("kept")));
    }
}

//! In-memory fakes of every module trait, for tests.
//!
//! Enabled by the `testing` feature. Other crates add `firekeeper-core` with
//! `features = ["testing"]` to their `[dev-dependencies]`.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;

use crate::{
    BlobStream, CatalogEntry, CatalogSource, CommitOutcome, Error, Game, GameExit, GameId, Hash,
    Install, LaunchSpec, PathContext, Release, Result, Runner, RunningGame, SaveLocator, SaveSpec,
    SaveVersion, StorageBackend, VersionId,
};

/// The BLAKE3 hash of `bytes`, for building test data.
pub fn hash_of(bytes: &[u8]) -> Hash {
    Hash::from_bytes(*blake3::hash(bytes).as_bytes())
}

/// Wraps bytes in a [`BlobStream`].
pub fn blob_from_bytes(bytes: impl Into<Vec<u8>>) -> BlobStream {
    Box::pin(Cursor::new(bytes.into()))
}

/// Reads a whole [`BlobStream`] into memory.
pub async fn read_blob(mut blob: BlobStream) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    blob.read_to_end(&mut out).await?;
    Ok(out)
}

/// Locks a mutex, recovering the data if another test thread panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Default)]
struct StorageState {
    blobs: HashMap<Hash, Vec<u8>>,
    /// Versions per game, oldest first. The last one is the head.
    versions: HashMap<GameId, Vec<SaveVersion>>,
}

/// An in-memory [`StorageBackend`] that follows the whole trait contract:
/// it checks blob hashes, detects conflicts and refuses unsafe deletes.
///
/// Its grace period for unreferenced blobs is zero.
#[derive(Default)]
pub struct FakeStorage {
    state: Mutex<StorageState>,
}

impl FakeStorage {
    /// An empty store with ID `fake`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of blobs stored.
    pub fn blob_count(&self) -> usize {
        lock(&self.state).blobs.len()
    }
}

#[async_trait]
impl StorageBackend for FakeStorage {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn head(&self, game: GameId) -> Result<Option<SaveVersion>> {
        let state = lock(&self.state);
        Ok(state.versions.get(&game).and_then(|v| v.last()).cloned())
    }

    async fn list_versions(&self, game: GameId) -> Result<Vec<SaveVersion>> {
        let state = lock(&self.state);
        let mut versions = state.versions.get(&game).cloned().unwrap_or_default();
        versions.reverse();
        Ok(versions)
    }

    async fn missing_blobs(&self, hashes: &[Hash]) -> Result<Vec<Hash>> {
        let state = lock(&self.state);
        Ok(hashes
            .iter()
            .filter(|h| !state.blobs.contains_key(h))
            .copied()
            .collect())
    }

    async fn put_blob(&self, hash: Hash, data: BlobStream) -> Result<()> {
        let bytes = read_blob(data).await?;
        let actual = hash_of(&bytes);
        if actual != hash {
            return Err(Error::InvalidData(format!(
                "blob bytes hash to {actual}, not {hash}"
            )));
        }
        lock(&self.state).blobs.insert(hash, bytes);
        Ok(())
    }

    async fn get_blob(&self, hash: Hash) -> Result<BlobStream> {
        let state = lock(&self.state);
        let bytes = state
            .blobs
            .get(&hash)
            .ok_or_else(|| Error::NotFound(format!("blob {hash}")))?;
        Ok(blob_from_bytes(bytes.clone()))
    }

    async fn commit(&self, version: SaveVersion) -> Result<CommitOutcome> {
        let mut state = lock(&self.state);
        if let Some(file) = version
            .manifest
            .iter()
            .find(|f| !state.blobs.contains_key(&f.hash))
        {
            return Err(Error::InvalidData(format!(
                "blob {} for {} was not uploaded",
                file.hash, file.path
            )));
        }
        let history = state.versions.entry(version.game).or_default();
        match (history.last(), version.parent) {
            (None, None) => {}
            (Some(head), Some(parent)) if head.id == parent => {}
            (Some(head), _) => return Ok(CommitOutcome::Conflict { head: head.clone() }),
            (None, Some(parent)) => {
                return Err(Error::InvalidData(format!(
                    "parent version {parent} does not exist"
                )));
            }
        }
        history.push(version);
        Ok(CommitOutcome::Committed)
    }

    async fn set_pinned(&self, game: GameId, version: VersionId, pinned: bool) -> Result<()> {
        let mut state = lock(&self.state);
        let found = state
            .versions
            .get_mut(&game)
            .and_then(|history| history.iter_mut().find(|v| v.id == version))
            .ok_or_else(|| Error::NotFound(format!("version {version} of game {game}")))?;
        found.pinned = pinned;
        Ok(())
    }

    async fn delete_version(&self, game: GameId, version: VersionId) -> Result<()> {
        let mut state = lock(&self.state);
        let not_found = || Error::NotFound(format!("version {version} of game {game}"));
        let history = state.versions.get_mut(&game).ok_or_else(not_found)?;
        let index = history
            .iter()
            .position(|v| v.id == version)
            .ok_or_else(not_found)?;
        if history[index].pinned {
            return Err(Error::NotAllowed(format!("version {version} is pinned")));
        }
        if index + 1 == history.len() {
            return Err(Error::NotAllowed(format!(
                "version {version} is the current head"
            )));
        }
        history.remove(index);
        Ok(())
    }

    async fn remove_unreferenced_blobs(&self) -> Result<u64> {
        let mut state = lock(&self.state);
        let referenced: std::collections::HashSet<Hash> = state
            .versions
            .values()
            .flatten()
            .flat_map(|v| v.manifest.iter().map(|f| f.hash))
            .collect();
        let before = state.blobs.len();
        state.blobs.retain(|hash, _| referenced.contains(hash));
        Ok((before - state.blobs.len()) as u64)
    }
}

/// A [`SaveLocator`] that returns a fixed spec and resolves templates of the
/// form `<placeholder>/rest/of/path` from the [`PathContext`].
pub struct FakeLocator {
    id: &'static str,
    spec: Option<SaveSpec>,
}

impl FakeLocator {
    /// A locator that detects `spec` for every game.
    pub fn new(id: &'static str, spec: Option<SaveSpec>) -> Self {
        Self { id, spec }
    }
}

impl SaveLocator for FakeLocator {
    fn id(&self) -> &'static str {
        self.id
    }

    fn detect(&self, _game: &Game, _install: &Install) -> Option<SaveSpec> {
        self.spec.clone()
    }

    fn resolve(&self, spec: &SaveSpec, ctx: &PathContext) -> Result<Vec<PathBuf>> {
        spec.paths
            .iter()
            .map(|template| {
                let text = template.as_str();
                let (name, rest) = text
                    .strip_prefix('<')
                    .and_then(|t| t.split_once('>'))
                    .ok_or_else(|| {
                        Error::InvalidData(format!("{text:?} does not start with a placeholder"))
                    })?;
                let base = ctx
                    .get(name)
                    .ok_or_else(|| Error::NotFound(format!("placeholder <{name}>")))?;
                let mut path = base.to_path_buf();
                path.extend(rest.split('/').filter(|c| !c.is_empty()));
                Ok(path)
            })
            .collect()
    }
}

/// A [`CatalogSource`] with fixed entries and releases.
pub struct FakeCatalog {
    entries: Vec<CatalogEntry>,
    releases: HashMap<String, Release>,
}

impl FakeCatalog {
    /// A catalog with these entries and releases (keyed by entry ID).
    pub fn new(entries: Vec<CatalogEntry>, releases: HashMap<String, Release>) -> Self {
        Self { entries, releases }
    }
}

#[async_trait]
impl CatalogSource for FakeCatalog {
    fn id(&self) -> &'static str {
        "fake"
    }

    async fn entries(&self) -> Result<Vec<CatalogEntry>> {
        Ok(self.entries.clone())
    }

    async fn latest_release(&self, entry: &CatalogEntry) -> Result<Release> {
        self.releases
            .get(&entry.id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("release for {}", entry.id)))
    }
}

/// A [`Runner`] that records launches and reports an immediate exit.
pub struct FakeRunner {
    exit_code: Option<i32>,
    launches: Mutex<Vec<LaunchSpec>>,
}

impl FakeRunner {
    /// A runner whose games exit at once with `exit_code`.
    pub fn new(exit_code: Option<i32>) -> Self {
        Self {
            exit_code,
            launches: Mutex::new(Vec::new()),
        }
    }

    /// Every spec launched so far, in order.
    pub fn launches(&self) -> Vec<LaunchSpec> {
        lock(&self.launches).clone()
    }
}

impl Runner for FakeRunner {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn launch(&self, spec: &LaunchSpec) -> Result<RunningGame> {
        lock(&self.launches).push(spec.clone());
        let (sender, receiver) = oneshot::channel();
        // The receiver is alive, so this cannot fail.
        let _ = sender.send(Ok(GameExit {
            code: self.exit_code,
        }));
        Ok(RunningGame::new(None, receiver))
    }
}

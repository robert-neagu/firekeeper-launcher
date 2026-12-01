//! A [`StorageBackend`] that keeps everything in a local folder.
//!
//! Meant for development, testing and single-PC use. Layout:
//!
//! ```text
//! <root>/
//!   blobs/ab/cd/abcd…               one file per blob, named by its BLAKE3 hash
//!   games/<game-id>/head             the head version's ID
//!   games/<game-id>/versions/00000001-<version-id>.json
//!   tmp/                             uploads and rewrites in progress
//! ```
//!
//! Version files are numbered in commit order, so history is listed in the
//! order commits happened. Every write goes to `tmp/` first and is renamed
//! into place, so a crash never leaves a half-written blob or version.
//!
//! Commits, pins, deletes and cleanup are serialised within one process.
//! Two processes writing the same folder at once are not supported.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use firekeeper_core::{
    BlobStream, CommitOutcome, Error, GameId, Hash, Result, SaveVersion, StorageBackend, VersionId,
};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

/// Default time an unreferenced blob is kept, so an upload whose commit has
/// not happened yet is not removed by cleanup.
pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(60 * 60);

const CHUNK: usize = 64 * 1024;

/// A storage backend in a local folder.
pub struct LocalStorage {
    root: PathBuf,
    grace: Duration,
    /// Serialises metadata changes.
    lock: Mutex<()>,
    /// Makes temporary file names unique.
    counter: AtomicU64,
}

impl LocalStorage {
    /// Opens (and creates if needed) a store in `root`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        for dir in ["blobs", "games", "tmp"] {
            std::fs::create_dir_all(root.join(dir))?;
        }
        Ok(Self {
            root,
            grace: DEFAULT_GRACE_PERIOD,
            lock: Mutex::new(()),
            counter: AtomicU64::new(0),
        })
    }

    /// Sets how long unreferenced blobs are kept before cleanup removes
    /// them. Tests use zero.
    pub fn with_grace_period(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// The store's folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn blob_path(&self, hash: &Hash) -> PathBuf {
        let hex = hash.to_hex();
        self.root
            .join("blobs")
            .join(&hex[0..2])
            .join(&hex[2..4])
            .join(hex)
    }

    fn game_dir(&self, game: GameId) -> PathBuf {
        self.root.join("games").join(game.to_string())
    }

    fn versions_dir(&self, game: GameId) -> PathBuf {
        self.game_dir(game).join("versions")
    }

    fn head_path(&self, game: GameId) -> PathBuf {
        self.game_dir(game).join("head")
    }

    /// A fresh path in `tmp/`.
    fn tmp_path(&self) -> PathBuf {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        self.root
            .join("tmp")
            .join(format!("{}-{n}", std::process::id()))
    }

    /// Writes `bytes` to `path` through a temporary file and a rename.
    async fn write_atomically(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await?;
        }
        let tmp = self.tmp_path();
        let mut file = fs::File::create(&tmp).await?;
        file.write_all(bytes).await?;
        file.sync_all().await?;
        drop(file);
        fs::rename(&tmp, path).await?;
        Ok(())
    }

    /// The version files of a game: (commit number, ID, path), oldest first.
    async fn version_files(&self, game: GameId) -> Result<Vec<(u64, VersionId, PathBuf)>> {
        let dir = self.versions_dir(game);
        let mut entries = match fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut out = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            let Some(parsed) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(parse_version_file_name)
            else {
                tracing::warn!(path = %path.display(), "ignoring an unexpected file in the store");
                continue;
            };
            out.push((parsed.0, parsed.1, path));
        }
        out.sort_by_key(|(seq, _, _)| *seq);
        Ok(out)
    }

    async fn read_version(&self, path: &Path) -> Result<SaveVersion> {
        let bytes = fs::read(path).await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| Error::InvalidData(format!("{}: {e}", path.display())))
    }

    async fn head_id(&self, game: GameId) -> Result<Option<VersionId>> {
        match fs::read_to_string(self.head_path(game)).await {
            Ok(text) => text
                .trim()
                .parse()
                .map(Some)
                .map_err(|e| Error::InvalidData(format!("head of game {game}: {e}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    async fn find_version(&self, game: GameId, id: VersionId) -> Result<PathBuf> {
        self.version_files(game)
            .await?
            .into_iter()
            .find(|(_, vid, _)| *vid == id)
            .map(|(_, _, path)| path)
            .ok_or_else(|| Error::NotFound(format!("version {id} of game {game}")))
    }

    async fn blob_exists(&self, hash: &Hash) -> Result<bool> {
        Ok(fs::try_exists(self.blob_path(hash)).await?)
    }

    /// Every hash referenced by any version of any game.
    async fn referenced_hashes(&self) -> Result<std::collections::HashSet<Hash>> {
        let mut referenced = std::collections::HashSet::new();
        let mut games = fs::read_dir(self.root.join("games")).await?;
        while let Some(entry) = games.next_entry().await? {
            let Some(game) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
                continue;
            };
            for (_, _, path) in self.version_files(game).await? {
                let version = self.read_version(&path).await?;
                referenced.extend(version.manifest.iter().map(|f| f.hash));
            }
        }
        Ok(referenced)
    }

    /// Whether a file is older than the grace period.
    async fn past_grace(&self, path: &Path) -> Result<bool> {
        if self.grace.is_zero() {
            return Ok(true);
        }
        let modified = fs::metadata(path).await?.modified()?;
        let age = SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default();
        Ok(age >= self.grace)
    }

    /// Files exactly three levels below `blobs/`.
    async fn blob_files(&self) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        let mut level1 = fs::read_dir(self.root.join("blobs")).await?;
        while let Some(a) = level1.next_entry().await? {
            if !a.file_type().await?.is_dir() {
                continue;
            }
            let mut level2 = fs::read_dir(a.path()).await?;
            while let Some(b) = level2.next_entry().await? {
                if !b.file_type().await?.is_dir() {
                    continue;
                }
                let mut files = fs::read_dir(b.path()).await?;
                while let Some(f) = files.next_entry().await? {
                    if f.file_type().await?.is_file() {
                        out.push(f.path());
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Parses `00000001-<uuid>.json`.
fn parse_version_file_name(name: &str) -> Option<(u64, VersionId)> {
    let stem = name.strip_suffix(".json")?;
    let (seq, id) = stem.split_once('-')?;
    Some((seq.parse().ok()?, id.parse().ok()?))
}

#[async_trait]
impl StorageBackend for LocalStorage {
    fn id(&self) -> &'static str {
        "local"
    }

    async fn head(&self, game: GameId) -> Result<Option<SaveVersion>> {
        let Some(id) = self.head_id(game).await? else {
            return Ok(None);
        };
        let path = self.find_version(game, id).await?;
        self.read_version(&path).await.map(Some)
    }

    async fn list_versions(&self, game: GameId) -> Result<Vec<SaveVersion>> {
        let mut out = Vec::new();
        for (_, _, path) in self.version_files(game).await?.into_iter().rev() {
            out.push(self.read_version(&path).await?);
        }
        Ok(out)
    }

    async fn missing_blobs(&self, hashes: &[Hash]) -> Result<Vec<Hash>> {
        let mut missing = Vec::new();
        for hash in hashes {
            if !self.blob_exists(hash).await? {
                missing.push(*hash);
            }
        }
        Ok(missing)
    }

    async fn put_blob(&self, hash: Hash, mut data: BlobStream) -> Result<()> {
        let tmp = self.tmp_path();
        let result = async {
            let mut file = fs::File::create(&tmp).await?;
            let mut hasher = blake3::Hasher::new();
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = data.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                file.write_all(&buf[..n]).await?;
            }
            file.sync_all().await?;
            let actual = Hash::from_bytes(*hasher.finalize().as_bytes());
            if actual != hash {
                return Err(Error::InvalidData(format!(
                    "blob bytes hash to {actual}, not {hash}"
                )));
            }
            let target = self.blob_path(&hash);
            if fs::try_exists(&target).await? {
                return Ok(());
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).await?;
            }
            fs::rename(&tmp, &target).await?;
            Ok(())
        }
        .await;
        // Whatever happened, do not leave the temporary file behind.
        if fs::try_exists(&tmp).await.unwrap_or(false) {
            let _ = fs::remove_file(&tmp).await;
        }
        result
    }

    async fn get_blob(&self, hash: Hash) -> Result<BlobStream> {
        match fs::File::open(self.blob_path(&hash)).await {
            Ok(file) => Ok(Box::pin(file)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(Error::NotFound(format!("blob {hash}")))
            }
            Err(err) => Err(err.into()),
        }
    }

    async fn commit(&self, version: SaveVersion) -> Result<CommitOutcome> {
        let _guard = self.lock.lock().await;
        let game = version.game;

        let mut wanted: Vec<Hash> = version.manifest.iter().map(|f| f.hash).collect();
        wanted.sort();
        wanted.dedup();
        let missing = self.missing_blobs(&wanted).await?;
        if !missing.is_empty() {
            return Err(Error::MissingBlobs(missing));
        }

        match (self.head_id(game).await?, version.parent) {
            (None, None) => {}
            (Some(head), Some(parent)) if head == parent => {}
            (Some(head), _) => {
                let path = self.find_version(game, head).await?;
                let head = self.read_version(&path).await?;
                return Ok(CommitOutcome::Conflict { head });
            }
            (None, Some(parent)) => {
                return Err(Error::InvalidData(format!(
                    "parent version {parent} does not exist"
                )));
            }
        }

        let next = self
            .version_files(game)
            .await?
            .last()
            .map_or(1, |(seq, _, _)| seq + 1);
        let path = self
            .versions_dir(game)
            .join(format!("{next:08}-{}.json", version.id));
        let json =
            serde_json::to_vec_pretty(&version).map_err(|e| Error::InvalidData(e.to_string()))?;
        self.write_atomically(&path, &json).await?;
        self.write_atomically(&self.head_path(game), version.id.to_string().as_bytes())
            .await?;
        Ok(CommitOutcome::Committed)
    }

    async fn set_pinned(&self, game: GameId, version: VersionId, pinned: bool) -> Result<()> {
        let _guard = self.lock.lock().await;
        let path = self.find_version(game, version).await?;
        let mut stored = self.read_version(&path).await?;
        stored.pinned = pinned;
        let json =
            serde_json::to_vec_pretty(&stored).map_err(|e| Error::InvalidData(e.to_string()))?;
        self.write_atomically(&path, &json).await
    }

    async fn delete_version(&self, game: GameId, version: VersionId) -> Result<()> {
        let _guard = self.lock.lock().await;
        let path = self.find_version(game, version).await?;
        if self.read_version(&path).await?.pinned {
            return Err(Error::NotAllowed(format!("version {version} is pinned")));
        }
        if self.head_id(game).await? == Some(version) {
            return Err(Error::NotAllowed(format!(
                "version {version} is the current head"
            )));
        }
        fs::remove_file(&path).await?;
        Ok(())
    }

    async fn remove_unreferenced_blobs(&self) -> Result<u64> {
        let _guard = self.lock.lock().await;
        let referenced = self.referenced_hashes().await?;
        let mut removed = 0;
        for path in self.blob_files().await? {
            let hash: Option<Hash> = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.parse().ok());
            let Some(hash) = hash else { continue };
            if referenced.contains(&hash) || !self.past_grace(&path).await? {
                continue;
            }
            fs::remove_file(&path).await?;
            removed += 1;
        }
        // Leftovers from interrupted uploads.
        let mut tmp = fs::read_dir(self.root.join("tmp")).await?;
        while let Some(entry) = tmp.next_entry().await? {
            if self.past_grace(&entry.path()).await? {
                let _ = fs::remove_file(entry.path()).await;
            }
        }
        Ok(removed)
    }
}

//! The server's [`StorageBackend`]: versions in SQLite, blobs as files.
//!
//! Blobs live at `<data>/blobs/ab/cd/<hash>.zst`, zstd-compressed. Uploads
//! are compressed into `<data>/tmp/` while their uncompressed bytes are
//! hashed, then renamed into place; downloads are decompressed on the fly,
//! so the API and every hash stay about the uncompressed contents. A blob
//! stored without the suffix (by a server from before compression) is
//! served as it is. The suffix, not the content, says which form a file is,
//! because a save file may itself start like a zstd frame.
//! Commits, pins and deletes are serialised by a lock, since the server is
//! one process.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use async_compression::Level;
use async_compression::tokio::bufread::ZstdDecoder;
use async_compression::tokio::write::ZstdEncoder;
use async_trait::async_trait;
use firekeeper_core::{
    BlobStream, CommitOutcome, Error, GameId, Hash, Result, SaveVersion, StorageBackend, VersionId,
};
use sqlx::{Row, SqlitePool};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

/// Default time an unreferenced blob is kept before cleanup removes it.
pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(60 * 60);

const CHUNK: usize = 64 * 1024;

/// zstd level for stored blobs: zstd's default, fast and a good ratio for
/// typical save files.
const ZSTD_LEVEL: i32 = 3;

/// File name suffix of compressed blobs.
const ZSTD_SUFFIX: &str = ".zst";

/// Versions in SQLite and blobs on disk, for one user.
pub struct SqliteStorage {
    pool: SqlitePool,
    data_dir: PathBuf,
    user_id: String,
    grace: Duration,
    lock: Mutex<()>,
    counter: AtomicU64,
}

fn db_err(e: sqlx::Error) -> Error {
    Error::Other(Box::new(e))
}

fn json_err(e: serde_json::Error) -> Error {
    Error::InvalidData(e.to_string())
}

impl SqliteStorage {
    /// Storage for `user_id` using `pool` and blob files under `data_dir`.
    pub fn new(pool: SqlitePool, data_dir: &Path, user_id: &str) -> Result<Self> {
        for dir in ["blobs", "tmp"] {
            std::fs::create_dir_all(data_dir.join(dir))?;
        }
        Ok(Self {
            pool,
            data_dir: data_dir.to_path_buf(),
            user_id: user_id.to_owned(),
            grace: DEFAULT_GRACE_PERIOD,
            lock: Mutex::new(()),
            counter: AtomicU64::new(0),
        })
    }

    /// Sets how long unreferenced blobs are kept. Tests use zero.
    pub fn with_grace_period(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// Every game that has at least one version.
    pub async fn games(&self) -> Result<Vec<GameId>> {
        let rows =
            sqlx::query("SELECT DISTINCT game_id FROM versions WHERE user_id = ? ORDER BY game_id")
                .bind(&self.user_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
        rows.iter()
            .map(|r| {
                r.get::<String, _>(0)
                    .parse::<GameId>()
                    .map_err(|e| Error::InvalidData(e.to_string()))
            })
            .collect()
    }

    /// Where a blob is stored (compressed).
    fn blob_path(&self, hash: &Hash) -> PathBuf {
        let mut path = self.legacy_blob_path(hash).into_os_string();
        path.push(ZSTD_SUFFIX);
        PathBuf::from(path)
    }

    /// Where a server from before compression stored a blob, uncompressed.
    fn legacy_blob_path(&self, hash: &Hash) -> PathBuf {
        let hex = hash.to_hex();
        self.data_dir
            .join("blobs")
            .join(&hex[0..2])
            .join(&hex[2..4])
            .join(hex)
    }

    /// Whether the blob is stored, in either form.
    async fn has_blob(&self, hash: &Hash) -> Result<bool> {
        Ok(fs::try_exists(self.blob_path(hash)).await?
            || fs::try_exists(self.legacy_blob_path(hash)).await?)
    }

    fn tmp_path(&self) -> PathBuf {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        self.data_dir
            .join("tmp")
            .join(format!("{}-{n}", std::process::id()))
    }

    async fn head_id(&self, game: GameId) -> Result<Option<VersionId>> {
        let row = sqlx::query("SELECT version_id FROM heads WHERE user_id = ? AND game_id = ?")
            .bind(&self.user_id)
            .bind(game.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.map(|r| {
            r.get::<String, _>(0)
                .parse::<VersionId>()
                .map_err(|e| Error::InvalidData(e.to_string()))
        })
        .transpose()
    }

    async fn version(&self, game: GameId, id: VersionId) -> Result<Option<SaveVersion>> {
        let row =
            sqlx::query("SELECT data FROM versions WHERE user_id = ? AND game_id = ? AND id = ?")
                .bind(&self.user_id)
                .bind(game.to_string())
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;
        row.map(|r| serde_json::from_str(&r.get::<String, _>(0)).map_err(json_err))
            .transpose()
    }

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
}

#[async_trait]
impl StorageBackend for SqliteStorage {
    fn id(&self) -> &'static str {
        "firekeeper-server-sqlite"
    }

    async fn head(&self, game: GameId) -> Result<Option<SaveVersion>> {
        match self.head_id(game).await? {
            Some(id) => self.version(game, id).await,
            None => Ok(None),
        }
    }

    async fn list_versions(&self, game: GameId) -> Result<Vec<SaveVersion>> {
        let rows = sqlx::query(
            "SELECT data FROM versions WHERE user_id = ? AND game_id = ? ORDER BY seq DESC",
        )
        .bind(&self.user_id)
        .bind(game.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter()
            .map(|r| serde_json::from_str(&r.get::<String, _>(0)).map_err(json_err))
            .collect()
    }

    async fn missing_blobs(&self, hashes: &[Hash]) -> Result<Vec<Hash>> {
        let mut missing = Vec::new();
        for hash in hashes {
            if !self.has_blob(hash).await? {
                missing.push(*hash);
            }
        }
        Ok(missing)
    }

    async fn put_blob(&self, hash: Hash, mut data: BlobStream) -> Result<()> {
        let tmp = self.tmp_path();
        let result = async {
            let file = fs::File::create(&tmp).await?;
            let mut encoder = ZstdEncoder::with_quality(file, Level::Precise(ZSTD_LEVEL));
            let mut hasher = blake3::Hasher::new();
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = data.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                encoder.write_all(&buf[..n]).await?;
            }
            encoder.shutdown().await?;
            encoder.into_inner().sync_all().await?;
            let actual = Hash::from_bytes(*hasher.finalize().as_bytes());
            if actual != hash {
                return Err(Error::InvalidData(format!(
                    "blob bytes hash to {actual}, not {hash}"
                )));
            }
            let target = self.blob_path(&hash);
            if self.has_blob(&hash).await? {
                return Ok(());
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).await?;
            }
            fs::rename(&tmp, &target).await?;
            Ok(())
        }
        .await;
        if fs::try_exists(&tmp).await.unwrap_or(false) {
            let _ = fs::remove_file(&tmp).await;
        }
        result
    }

    async fn get_blob(&self, hash: Hash) -> Result<BlobStream> {
        match fs::File::open(self.blob_path(&hash)).await {
            Ok(file) => return Ok(Box::pin(ZstdDecoder::new(BufReader::new(file)))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        match fs::File::open(self.legacy_blob_path(&hash)).await {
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
                let head = self
                    .version(game, head)
                    .await?
                    .ok_or_else(|| Error::InvalidData(format!("head {head} is missing")))?;
                return Ok(CommitOutcome::Conflict { head });
            }
            (None, Some(parent)) => {
                return Err(Error::InvalidData(format!(
                    "parent version {parent} does not exist"
                )));
            }
        }
        let data = serde_json::to_string(&version).map_err(json_err)?;
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let seq: i64 = sqlx::query(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM versions WHERE user_id = ? AND game_id = ?",
        )
        .bind(&self.user_id)
        .bind(game.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?
        .get(0);
        sqlx::query(
            "INSERT INTO versions (id, user_id, game_id, seq, data) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(version.id.to_string())
        .bind(&self.user_id)
        .bind(game.to_string())
        .bind(seq)
        .bind(data)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        sqlx::query(
            "INSERT INTO heads (user_id, game_id, version_id) VALUES (?, ?, ?) \
             ON CONFLICT (user_id, game_id) DO UPDATE SET version_id = excluded.version_id",
        )
        .bind(&self.user_id)
        .bind(game.to_string())
        .bind(version.id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(CommitOutcome::Committed)
    }

    async fn set_pinned(&self, game: GameId, version: VersionId, pinned: bool) -> Result<()> {
        let _guard = self.lock.lock().await;
        let mut stored = self
            .version(game, version)
            .await?
            .ok_or_else(|| Error::NotFound(format!("version {version} of game {game}")))?;
        stored.pinned = pinned;
        sqlx::query("UPDATE versions SET data = ? WHERE user_id = ? AND id = ?")
            .bind(serde_json::to_string(&stored).map_err(json_err)?)
            .bind(&self.user_id)
            .bind(version.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn delete_version(&self, game: GameId, version: VersionId) -> Result<()> {
        let _guard = self.lock.lock().await;
        let stored = self
            .version(game, version)
            .await?
            .ok_or_else(|| Error::NotFound(format!("version {version} of game {game}")))?;
        if stored.pinned {
            return Err(Error::NotAllowed(format!("version {version} is pinned")));
        }
        if self.head_id(game).await? == Some(version) {
            return Err(Error::NotAllowed(format!(
                "version {version} is the current head"
            )));
        }
        sqlx::query("DELETE FROM versions WHERE user_id = ? AND id = ?")
            .bind(&self.user_id)
            .bind(version.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn remove_unreferenced_blobs(&self) -> Result<u64> {
        let _guard = self.lock.lock().await;
        let rows = sqlx::query("SELECT data FROM versions")
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        let mut referenced = HashSet::new();
        for row in rows {
            let version: SaveVersion =
                serde_json::from_str(&row.get::<String, _>(0)).map_err(json_err)?;
            referenced.extend(version.manifest.iter().map(|f| f.hash));
        }
        let mut removed = 0;
        let mut stack = vec![self.data_dir.join("blobs")];
        while let Some(dir) = stack.pop() {
            let mut entries = fs::read_dir(&dir).await?;
            while let Some(entry) = entries.next_entry().await? {
                let path = entry.path();
                if entry.file_type().await?.is_dir() {
                    stack.push(path);
                    continue;
                }
                let hash: Option<Hash> = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.strip_suffix(ZSTD_SUFFIX).unwrap_or(n))
                    .and_then(|n| n.parse().ok());
                let Some(hash) = hash else { continue };
                if !referenced.contains(&hash) && self.past_grace(&path).await? {
                    fs::remove_file(&path).await?;
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }
}

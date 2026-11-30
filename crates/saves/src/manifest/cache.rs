//! Downloading the manifest and caching it on disk.
//!
//! The cache folder holds `manifest.yaml` and `manifest.json` (the ETag and
//! when it was last fetched). A download is parsed before anything is
//! written, and files are replaced by renaming, so a failed or corrupt
//! download never replaces a good cache.

use std::fs;
use std::path::{Path, PathBuf};

use firekeeper_core::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Manifest, ManifestError};

/// Where the manifest is downloaded from.
pub const MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/master/data/manifest.yaml";

/// The cache is refreshed when it is older than this (one week).
pub const REFRESH_AFTER_SECS: i64 = 7 * 24 * 60 * 60;

const MANIFEST_FILE: &str = "manifest.yaml";
const INFO_FILE: &str = "manifest.json";

/// What the cache knows about its copy of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheInfo {
    /// The server's ETag for the cached copy, if it sent one.
    pub etag: Option<String>,
    /// When the copy was last downloaded or confirmed unchanged.
    pub fetched_at: Timestamp,
}

/// The result of [`ManifestCache::refresh`].
#[derive(Debug)]
pub enum RefreshOutcome {
    /// A new manifest was downloaded and cached.
    Updated(Manifest),
    /// The server said the cached copy is current.
    NotModified,
}

/// A folder holding a cached copy of the manifest.
#[derive(Debug, Clone)]
pub struct ManifestCache {
    dir: PathBuf,
}

impl ManifestCache {
    /// A cache in `dir`. The folder is created when something is stored.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The cache folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.join(MANIFEST_FILE)
    }

    fn info_path(&self) -> PathBuf {
        self.dir.join(INFO_FILE)
    }

    /// What the cache knows about its copy, or `None` if it has none.
    pub fn info(&self) -> Result<Option<CacheInfo>, ManifestError> {
        if !self.manifest_path().is_file() {
            return Ok(None);
        }
        match fs::read(self.info_path()) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Whether the cached copy is missing or older than a week.
    pub fn is_stale(&self, now: Timestamp) -> Result<bool, ManifestError> {
        let Some(info) = self.info()? else {
            return Ok(true);
        };
        let age_nanos = now.unix_nanos() - info.fetched_at.unix_nanos();
        Ok(age_nanos > i128::from(REFRESH_AFTER_SECS) * 1_000_000_000)
    }

    /// Loads the cached manifest, if there is one.
    ///
    /// Parsing the full manifest takes a moment; call this off the UI thread
    /// (for example in `tokio::task::spawn_blocking`).
    pub fn load(&self) -> Result<Option<Manifest>, ManifestError> {
        match fs::read_to_string(self.manifest_path()) {
            Ok(yaml) => Manifest::parse(&yaml).map(Some),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Parses `yaml` and, only if it is valid, stores it as the cached copy.
    pub fn store(
        &self,
        yaml: &str,
        etag: Option<String>,
        now: Timestamp,
    ) -> Result<Manifest, ManifestError> {
        let manifest = Manifest::parse(yaml)?;
        fs::create_dir_all(&self.dir)?;
        write_atomically(&self.manifest_path(), yaml.as_bytes())?;
        self.write_info(&CacheInfo {
            etag,
            fetched_at: now,
        })?;
        Ok(manifest)
    }

    /// Records that the cached copy was confirmed current at `now`.
    pub fn touch(&self, now: Timestamp) -> Result<(), ManifestError> {
        let etag = self.info()?.and_then(|info| info.etag);
        self.write_info(&CacheInfo {
            etag,
            fetched_at: now,
        })
    }

    fn write_info(&self, info: &CacheInfo) -> Result<(), ManifestError> {
        let json = serde_json::to_vec_pretty(info)?;
        write_atomically(&self.info_path(), &json)
    }

    /// Downloads the manifest from `url` unless the server says the cached
    /// copy is current (using its ETag).
    ///
    /// The download is parsed before it replaces the cache. Parsing blocks
    /// for a moment; see [`Self::load`].
    pub async fn refresh(
        &self,
        client: &reqwest::Client,
        url: &str,
    ) -> Result<RefreshOutcome, ManifestError> {
        let download = |e: reqwest::Error| ManifestError::Download(e.to_string());
        let mut request = client.get(url);
        if let Some(etag) = self.info()?.and_then(|info| info.etag) {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = request.send().await.map_err(download)?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            self.touch(Timestamp::now())?;
            return Ok(RefreshOutcome::NotModified);
        }
        let response = response.error_for_status().map_err(download)?;
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let yaml = response.text().await.map_err(download)?;
        let manifest = self.store(&yaml, etag, Timestamp::now())?;
        Ok(RefreshOutcome::Updated(manifest))
    }
}

/// Writes to a temporary file next to `path`, then renames it over `path`.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), ManifestError> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

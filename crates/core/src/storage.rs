//! The [`StorageBackend`] extension point.

use std::pin::Pin;

use async_trait::async_trait;
use tokio::io::AsyncRead;

use crate::{GameId, Hash, Result, SaveVersion};

/// A stream of blob bytes. Blobs can be large, so they are never required to
/// fit in memory.
pub type BlobStream = Pin<Box<dyn AsyncRead + Send>>;

/// The result of [`StorageBackend::commit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    /// The version is now the head.
    Committed,
    /// The version's parent is not the current head, so it was not committed.
    Conflict {
        /// The current head, for the conflict screen.
        head: SaveVersion,
    },
}

/// Where save blobs and version metadata are stored.
///
/// Every backend must behave the same; the storage conformance suite
/// (step 1.5) checks this.
#[async_trait]
pub trait StorageBackend: Send + Sync {
    /// Stable ID, such as `local` or `firekeeper-server`.
    fn id(&self) -> &'static str;

    /// The current head version of a game, or `None` if it has no versions.
    async fn head(&self, game: GameId) -> Result<Option<SaveVersion>>;

    /// Every stored version of a game, newest first.
    async fn list_versions(&self, game: GameId) -> Result<Vec<SaveVersion>>;

    /// Which of `hashes` the backend does not have yet.
    async fn missing_blobs(&self, hashes: &[Hash]) -> Result<Vec<Hash>>;

    /// Stores a blob. Storing a blob that already exists is not an error.
    async fn put_blob(&self, hash: Hash, data: BlobStream) -> Result<()>;

    /// Reads a blob. Returns [`crate::Error::NotFound`] if it does not exist.
    async fn get_blob(&self, hash: Hash) -> Result<BlobStream>;

    /// Makes `version` the new head if its parent is the current head.
    ///
    /// Every blob in the version's manifest must already be stored.
    async fn commit(&self, version: SaveVersion) -> Result<CommitOutcome>;
}

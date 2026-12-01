//! The [`StorageBackend`] extension point.

use std::pin::Pin;

use async_trait::async_trait;
use tokio::io::AsyncRead;

use crate::{GameId, Hash, Result, SaveVersion, VersionId};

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
/// Every backend must behave the same; the storage conformance suite in
/// `firekeeper_core::testing::conformance` checks this.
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
    ///
    /// Backends must hash the bytes they receive with BLAKE3 and reject the
    /// blob with [`crate::Error::InvalidData`] if the result is not `hash`,
    /// storing nothing. A blob store that trusts the client's hash can be
    /// corrupted by one bad upload.
    async fn put_blob(&self, hash: Hash, data: BlobStream) -> Result<()>;

    /// Reads a blob. Returns [`crate::Error::NotFound`] if it does not exist.
    async fn get_blob(&self, hash: Hash) -> Result<BlobStream>;

    /// Makes `version` the new head if its parent is the current head
    /// (`None` when the game has no versions yet).
    ///
    /// Every blob in the version's manifest must already be stored; if any
    /// is missing, returns [`crate::Error::MissingBlobs`] listing them and
    /// commits nothing. A parent that is not the head is a conflict; a parent
    /// when the game has no versions is [`crate::Error::InvalidData`].
    ///
    /// A backend that authenticates devices may store the device it
    /// authenticated instead of `version.device`. Every other field is stored
    /// exactly as given.
    async fn commit(&self, version: SaveVersion) -> Result<CommitOutcome>;

    /// Pins or unpins a version. Pinned versions are never deleted.
    ///
    /// Returns [`crate::Error::NotFound`] if the game has no such version.
    async fn set_pinned(&self, game: GameId, version: VersionId, pinned: bool) -> Result<()>;

    /// Deletes one version's metadata. Its blobs stay until
    /// [`Self::remove_unreferenced_blobs`] runs.
    ///
    /// Returns [`crate::Error::NotAllowed`] if the version is pinned or is the
    /// current head, so deleting can never move the head, and
    /// [`crate::Error::NotFound`] if the game has no such version.
    async fn delete_version(&self, game: GameId, version: VersionId) -> Result<()>;

    /// Removes every blob that no stored version refers to, and returns how
    /// many were removed.
    ///
    /// A blob uploaded for a commit that has not happened yet is unreferenced
    /// too. Backends should keep blobs uploaded within a grace period (their
    /// own config) so an upload in progress is not broken. If one is removed
    /// anyway, the commit fails with [`crate::Error::InvalidData`] and the
    /// client uploads it again, so no save data is lost.
    async fn remove_unreferenced_blobs(&self) -> Result<u64>;
}

//! The [`CatalogSource`] extension point.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{CatalogEntry, Result, Timestamp};

/// One downloadable file attached to a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    /// File name, matched against the entry's asset pattern.
    pub name: String,
    /// HTTPS download URL on the entry's host.
    pub url: String,
    /// Size in bytes, as reported by the host.
    pub size: u64,
}

/// A published release of a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Release tag, such as `v1.2.0`.
    pub tag: String,
    /// When it was published, if the host says.
    pub published_at: Option<Timestamp>,
    /// Files attached to the release.
    pub assets: Vec<ReleaseAsset>,
}

/// Supplies installable entries: a catalog JSON file, a single repo URL and,
/// later, other stores.
#[async_trait]
pub trait CatalogSource: Send + Sync {
    /// Stable ID of this source.
    fn id(&self) -> &'static str;

    /// Every entry this source offers.
    async fn entries(&self) -> Result<Vec<CatalogEntry>>;

    /// The newest non-prerelease release of an entry.
    async fn latest_release(&self, entry: &CatalogEntry) -> Result<Release>;
}

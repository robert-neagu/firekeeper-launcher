//! The scheduled maintenance job: retention for every game, then removal of
//! blobs no version uses.
//!
//! The rules are the client's (`firekeeper_saves::retention`): keep the
//! latest version, every pinned version, the newest `keep_last`, and the
//! newest of each UTC day for `keep_daily_days`. Blobs uploaded within the
//! storage's grace period are never removed, so an upload in progress is
//! safe.

use std::sync::Arc;
use std::time::Duration;

use firekeeper_core::{Error, StorageBackend, Timestamp};
use firekeeper_saves::retention::{RetentionPolicy, versions_to_delete};

use crate::storage::SqliteStorage;

/// What one maintenance run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaintenanceReport {
    /// Games looked at.
    pub games: usize,
    /// Versions deleted.
    pub versions_deleted: usize,
    /// Versions the storage refused to delete (pinned or the head since the
    /// list was read).
    pub versions_refused: usize,
    /// Blobs removed.
    pub blobs_removed: u64,
}

/// Runs retention for every game, then removes unreferenced blobs.
pub async fn run_once(
    storage: &SqliteStorage,
    policy: &RetentionPolicy,
    now: Timestamp,
) -> firekeeper_core::Result<MaintenanceReport> {
    let mut report = MaintenanceReport::default();
    for game in storage.games().await? {
        report.games += 1;
        let versions = storage.list_versions(game).await?;
        for id in versions_to_delete(&versions, policy, now) {
            match storage.delete_version(game, id).await {
                Ok(()) => report.versions_deleted += 1,
                Err(Error::NotAllowed(_) | Error::NotFound(_)) => report.versions_refused += 1,
                Err(err) => return Err(err),
            }
        }
    }
    report.blobs_removed = storage.remove_unreferenced_blobs().await?;
    Ok(report)
}

/// Starts the job in the background: first after `first_delay`, then every
/// `interval`. A failed run is logged and retried at the next interval.
pub fn spawn(
    storage: Arc<SqliteStorage>,
    policy: RetentionPolicy,
    first_delay: Duration,
    interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(first_delay).await;
        loop {
            match run_once(&storage, &policy, Timestamp::now()).await {
                Ok(report) => tracing::info!(
                    games = report.games,
                    versions_deleted = report.versions_deleted,
                    versions_refused = report.versions_refused,
                    blobs_removed = report.blobs_removed,
                    "maintenance finished"
                ),
                Err(err) => tracing::error!(%err, "maintenance failed"),
            }
            tokio::time::sleep(interval).await;
        }
    })
}

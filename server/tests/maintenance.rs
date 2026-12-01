//! The maintenance job prunes versions and orphaned blobs as configured.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use firekeeper_core::testing::{blob_from_bytes, hash_of};
use firekeeper_core::{
    CommitOutcome, DeviceId, FileEntry, GameId, PathTemplate, RelPath, SaveVersion, StorageBackend,
    Timestamp, VersionId,
};
use firekeeper_saves::retention::RetentionPolicy;
use firekeeper_server::maintenance::{MaintenanceReport, run_once, spawn};
use firekeeper_server::storage::SqliteStorage;

async fn server() -> (Arc<SqliteStorage>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let options = firekeeper_server::Options {
        insecure_local: true,
        blob_grace: Duration::ZERO,
    };
    let server = firekeeper_server::open_with(dir.path(), &options)
        .await
        .unwrap();
    (server.storage, dir)
}

/// Commits `count` versions with distinct blobs; returns them oldest first.
async fn history(storage: &SqliteStorage, game: GameId, count: usize) -> Vec<SaveVersion> {
    let mut out: Vec<SaveVersion> = Vec::new();
    for i in 0..count {
        let contents = format!("{game} {i}");
        let hash = hash_of(contents.as_bytes());
        storage
            .put_blob(hash, blob_from_bytes(contents.clone()))
            .await
            .unwrap();
        let v = SaveVersion {
            id: VersionId::generate(),
            game,
            device: DeviceId::generate(),
            parent: out.last().map(|v| v.id),
            manifest: vec![FileEntry {
                root: PathTemplate::new("<home>/saves"),
                path: RelPath::new("slot.sav").unwrap(),
                size: contents.len() as u64,
                hash,
                mtime: Timestamp::now(),
            }],
            size: contents.len() as u64,
            created_at: Timestamp::now(),
            pinned: false,
        };
        assert_eq!(
            storage.commit(v.clone()).await.unwrap(),
            CommitOutcome::Committed
        );
        out.push(v);
    }
    out
}

const STRICT: RetentionPolicy = RetentionPolicy {
    keep_last: 2,
    keep_daily_days: 0,
};

#[tokio::test]
async fn one_run_prunes_every_game_and_its_blobs() {
    let (storage, _dir) = server().await;
    let (a, b) = (GameId::generate(), GameId::generate());
    let a_versions = history(&storage, a, 5).await;
    history(&storage, b, 1).await;
    storage.set_pinned(a, a_versions[0].id, true).await.unwrap();
    // An upload whose commit never happened.
    storage
        .put_blob(hash_of(b"stray"), blob_from_bytes(*b"stray"))
        .await
        .unwrap();

    let report = run_once(&storage, &STRICT, Timestamp::now()).await.unwrap();
    assert_eq!(
        report,
        MaintenanceReport {
            games: 2,
            versions_deleted: 2,
            versions_refused: 0,
            blobs_removed: 3,
        }
    );
    let left: Vec<_> = storage
        .list_versions(a)
        .await
        .unwrap()
        .iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(left, [a_versions[4].id, a_versions[3].id, a_versions[0].id]);
    assert_eq!(storage.list_versions(b).await.unwrap().len(), 1);

    // A second run has nothing left to do.
    let again = run_once(&storage, &STRICT, Timestamp::now()).await.unwrap();
    assert_eq!((again.versions_deleted, again.blobs_removed), (0, 0));
}

#[tokio::test]
async fn the_default_policy_keeps_recent_versions() {
    let (storage, _dir) = server().await;
    let game = GameId::generate();
    history(&storage, game, 5).await;
    let report = run_once(&storage, &RetentionPolicy::default(), Timestamp::now())
        .await
        .unwrap();
    assert_eq!(report.versions_deleted, 0);
    assert_eq!(storage.list_versions(game).await.unwrap().len(), 5);
}

#[tokio::test]
async fn the_grace_period_protects_fresh_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let server = firekeeper_server::open_with(dir.path(), &firekeeper_server::Options::default())
        .await
        .unwrap();
    server
        .storage
        .put_blob(hash_of(b"uploading"), blob_from_bytes(*b"uploading"))
        .await
        .unwrap();
    let report = run_once(&server.storage, &STRICT, Timestamp::now())
        .await
        .unwrap();
    assert_eq!(report.blobs_removed, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_scheduled_job_runs_on_its_own() {
    let (storage, _dir) = server().await;
    let game = GameId::generate();
    history(&storage, game, 4).await;
    let job = spawn(
        storage.clone(),
        STRICT,
        Duration::from_millis(10),
        Duration::from_secs(3600),
    );
    let mut pruned = false;
    for _ in 0..200 {
        if storage.list_versions(game).await.unwrap().len() == 2 {
            pruned = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    job.abort();
    assert!(pruned, "the job did not prune within 2 seconds");
}

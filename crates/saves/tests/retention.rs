//! Pruning versions and recovery folders against real storage and real
//! restores.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use firekeeper_core::testing::{FakeStorage, blob_from_bytes, hash_of};
use firekeeper_core::{
    CommitOutcome, DeviceId, FileEntry, GameId, PathContext, PathTemplate, RelPath, SaveSource,
    SaveSpec, SaveVersion, StorageBackend, Timestamp, VersionId,
};
use firekeeper_saves::restore::{RestoreOptions, plan_restore, restore};
use firekeeper_saves::retention::{
    RecoveryPolicy, RetentionPolicy, prune_recoveries, prune_versions,
};

const DAY: i128 = 86_400 * 1_000_000_000;

fn later(days: i128) -> Timestamp {
    Timestamp::from_unix_nanos(Timestamp::now().unix_nanos() + days * DAY).unwrap()
}

/// Commits `count` versions, each with its own blob; returns them oldest
/// first.
async fn history(storage: &FakeStorage, game: GameId, count: usize) -> Vec<SaveVersion> {
    let mut out: Vec<SaveVersion> = Vec::new();
    for i in 0..count {
        let contents = format!("save {i}");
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

#[tokio::test]
async fn pruning_deletes_old_versions_and_their_blobs() {
    let storage = FakeStorage::new();
    let game = GameId::generate();
    let versions = history(&storage, game, 5).await;
    storage
        .set_pinned(game, versions[0].id, true)
        .await
        .unwrap();
    let policy = RetentionPolicy {
        keep_last: 2,
        keep_daily_days: 0,
    };

    let dry = prune_versions(&storage, game, &policy, Timestamp::now(), true)
        .await
        .unwrap();
    assert_eq!(dry.deleted, [versions[2].id, versions[1].id]);
    assert_eq!(storage.list_versions(game).await.unwrap().len(), 5);
    assert_eq!(storage.blob_count(), 5);

    let done = prune_versions(&storage, game, &policy, Timestamp::now(), false)
        .await
        .unwrap();
    assert_eq!(done.deleted, dry.deleted);
    assert_eq!(done.blobs_removed, 2);
    let left: Vec<_> = storage
        .list_versions(game)
        .await
        .unwrap()
        .iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(left, [versions[4].id, versions[3].id, versions[0].id]);
}

#[tokio::test]
async fn the_daily_window_keeps_todays_newest() {
    let storage = FakeStorage::new();
    let game = GameId::generate();
    let versions = history(&storage, game, 3).await;
    // All three were made today: one per day keeps only the newest, which is
    // also the latest.
    let policy = RetentionPolicy {
        keep_last: 1,
        keep_daily_days: 30,
    };
    let report = prune_versions(&storage, game, &policy, Timestamp::now(), false)
        .await
        .unwrap();
    assert_eq!(report.deleted, [versions[1].id, versions[0].id]);
}

/// Makes `count` real recovery folders by restoring back and forth.
async fn recoveries(count: usize) -> (tempfile::TempDir, GameId) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let saves = home.join("saves");
    fs::create_dir_all(&saves).unwrap();
    let ctx = PathContext::new().with("home", &home);
    let spec = SaveSpec {
        source: SaveSource::Manual,
        paths: vec![PathTemplate::new("<home>/saves")],
        include: vec![],
        exclude: vec![],
        registry: vec![],
    };
    let storage = FakeStorage::new();
    let game = GameId::generate();
    let versions = history(&storage, game, 2).await;
    let recovery_root = dir.path().join("recovery");
    for i in 0..count {
        let version = &versions[i % 2];
        let options = RestoreOptions {
            remove_extra_files: true,
            windows_names: false,
        };
        let plan = plan_restore(version, &spec, &ctx, &options).unwrap();
        let report = restore(&plan, &storage, &recovery_root).await.unwrap();
        if i > 0 {
            assert!(report.recovery.is_some());
        }
    }
    (dir, game)
}

fn recovery_count(dir: &tempfile::TempDir, game: GameId) -> usize {
    fs::read_dir(dir.path().join("recovery").join(game.to_string()))
        .map(|d| d.count())
        .unwrap_or(0)
}

#[tokio::test]
async fn old_recovery_folders_beyond_the_newest_are_removed() {
    let (dir, game) = recoveries(5).await;
    let root = dir.path().join("recovery");
    let made = recovery_count(&dir, game);
    assert!(made >= 4, "expected recovery folders, got {made}");
    let policy = RecoveryPolicy {
        keep_last: 2,
        max_age_days: 30,
    };

    // Today they are all young, so nothing goes.
    let today = prune_recoveries(&root, game, &policy, Timestamp::now(), false)
        .await
        .unwrap();
    assert!(today.removed.is_empty());

    // 100 days later only the two newest stay. A dry run removes nothing.
    let dry = prune_recoveries(&root, game, &policy, later(100), true)
        .await
        .unwrap();
    assert_eq!(dry.removed.len(), made - 2);
    assert_eq!(recovery_count(&dir, game), made);
    prune_recoveries(&root, game, &policy, later(100), false)
        .await
        .unwrap();
    assert_eq!(recovery_count(&dir, game), 2);
}

#[tokio::test]
async fn unreadable_recovery_folders_are_never_removed() {
    let (dir, game) = recoveries(3).await;
    let root = dir.path().join("recovery");
    let stray = root.join(game.to_string()).join("not-a-recovery");
    fs::create_dir_all(&stray).unwrap();
    let none = RecoveryPolicy {
        keep_last: 0,
        max_age_days: 0,
    };
    let report = prune_recoveries(&root, game, &none, later(100), false)
        .await
        .unwrap();
    assert_eq!(report.unreadable, std::slice::from_ref(&stray));
    assert!(stray.is_dir());
    // The newest real one is still kept.
    assert_eq!(recovery_count(&dir, game), 2);
}

#[tokio::test]
async fn a_game_without_recovery_folders_is_fine() {
    let dir = tempfile::tempdir().unwrap();
    let report = prune_recoveries(
        dir.path(),
        GameId::generate(),
        &RecoveryPolicy::default(),
        Timestamp::now(),
        false,
    )
    .await
    .unwrap();
    assert!(report.removed.is_empty());
}

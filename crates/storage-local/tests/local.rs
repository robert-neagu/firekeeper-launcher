//! Behaviour specific to the local folder backend.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use firekeeper_core::testing::{blob_from_bytes, hash_of};
use firekeeper_core::{
    CommitOutcome, DeviceId, FileEntry, GameId, PathTemplate, RelPath, SaveVersion, StorageBackend,
    Timestamp, VersionId,
};
use firekeeper_storage_local::LocalStorage;

fn version(game: GameId, parent: Option<VersionId>, hash: firekeeper_core::Hash) -> SaveVersion {
    SaveVersion {
        id: VersionId::generate(),
        game,
        device: DeviceId::generate(),
        parent,
        manifest: vec![FileEntry {
            root: PathTemplate::new("<home>/saves"),
            path: RelPath::new("slot.sav").unwrap(),
            size: 4,
            hash,
            mtime: Timestamp::now(),
        }],
        size: 4,
        created_at: Timestamp::now(),
        pinned: false,
    }
}

#[tokio::test]
async fn data_survives_reopening_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let game = GameId::generate();
    let hash = hash_of(b"save");
    let first = version(game, None, hash);
    {
        let store = LocalStorage::open(dir.path()).unwrap();
        store
            .put_blob(hash, blob_from_bytes(*b"save"))
            .await
            .unwrap();
        assert_eq!(
            store.commit(first.clone()).await.unwrap(),
            CommitOutcome::Committed
        );
        store.set_pinned(game, first.id, true).await.unwrap();
    }
    let reopened = LocalStorage::open(dir.path()).unwrap();
    let head = reopened.head(game).await.unwrap().unwrap();
    assert_eq!(head.id, first.id);
    assert!(head.pinned);
    assert!(reopened.missing_blobs(&[hash]).await.unwrap().is_empty());
}

#[tokio::test]
async fn blobs_and_versions_are_laid_out_as_documented() {
    let dir = tempfile::tempdir().unwrap();
    let store = LocalStorage::open(dir.path()).unwrap();
    let game = GameId::generate();
    let hash = hash_of(b"save");
    store
        .put_blob(hash, blob_from_bytes(*b"save"))
        .await
        .unwrap();
    let v = version(game, None, hash);
    store.commit(v.clone()).await.unwrap();

    let hex = hash.to_hex();
    let blob = dir
        .path()
        .join("blobs")
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(&hex);
    assert_eq!(std::fs::read(blob).unwrap(), b"save");
    let game_dir = dir.path().join("games").join(game.to_string());
    assert_eq!(
        std::fs::read_to_string(game_dir.join("head")).unwrap(),
        v.id.to_string()
    );
    assert!(
        game_dir
            .join("versions")
            .join(format!("00000001-{}.json", v.id))
            .is_file()
    );
    // Nothing is left in tmp/.
    assert_eq!(
        std::fs::read_dir(dir.path().join("tmp")).unwrap().count(),
        0
    );
}

#[tokio::test]
async fn the_grace_period_protects_fresh_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let store = LocalStorage::open(dir.path())
        .unwrap()
        .with_grace_period(Duration::from_secs(3600));
    let hash = hash_of(b"not committed yet");
    store
        .put_blob(hash, blob_from_bytes(*b"not committed yet"))
        .await
        .unwrap();
    assert_eq!(store.remove_unreferenced_blobs().await.unwrap(), 0);
    assert!(store.missing_blobs(&[hash]).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_rejected_upload_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let store = LocalStorage::open(dir.path()).unwrap();
    let wrong = hash_of(b"expected");
    assert!(
        store
            .put_blob(wrong, blob_from_bytes(*b"actual"))
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_dir(dir.path().join("tmp")).unwrap().count(),
        0
    );
}

#[tokio::test]
async fn history_keeps_commit_order_after_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let store = LocalStorage::open(dir.path()).unwrap();
    let game = GameId::generate();
    let hash = hash_of(b"save");
    store
        .put_blob(hash, blob_from_bytes(*b"save"))
        .await
        .unwrap();
    let a = version(game, None, hash);
    store.commit(a.clone()).await.unwrap();
    let b = version(game, Some(a.id), hash);
    store.commit(b.clone()).await.unwrap();
    store.delete_version(game, a.id).await.unwrap();
    let c = version(game, Some(b.id), hash);
    store.commit(c.clone()).await.unwrap();
    let ids: Vec<_> = store
        .list_versions(game)
        .await
        .unwrap()
        .iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(ids, [c.id, b.id]);
    let game_dir = dir
        .path()
        .join("games")
        .join(game.to_string())
        .join("versions");
    assert!(game_dir.join(format!("00000003-{}.json", c.id)).is_file());
}

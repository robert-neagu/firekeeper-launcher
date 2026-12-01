//! The storage conformance suite: the rules every [`StorageBackend`] must
//! follow, as reusable checks.
//!
//! A backend crate runs the whole suite with one macro call in a test file:
//!
//! ```ignore
//! fn make() -> (MyBackend, tempfile::TempDir) { /* ... */ }
//! firekeeper_core::storage_conformance!(make);
//! ```
//!
//! `make` returns a fresh, empty backend and a guard kept alive for the test
//! (for example its temporary folder; use `()` if none). For a backend that
//! is created asynchronously, write `storage_conformance!(async make)` with
//! an `async fn make()`. The backend must
//! use a zero grace period for unreferenced blobs. The calling crate needs
//! `tokio` with the `macros` and `rt` features in its dev-dependencies.

use crate::testing::{blob_from_bytes, hash_of, read_blob};
use crate::{
    CommitOutcome, DeviceId, Error, FileEntry, GameId, Hash, PathTemplate, RelPath, SaveVersion,
    StorageBackend, Timestamp, VersionId,
};

/// Uploads `contents` and returns its hash.
async fn upload(backend: &dyn StorageBackend, contents: &[u8]) -> Hash {
    let hash = hash_of(contents);
    backend
        .put_blob(hash, blob_from_bytes(contents))
        .await
        .unwrap_or_else(|e| panic!("put_blob failed: {e}"));
    hash
}

fn file(name: &str, hash: Hash, size: u64) -> FileEntry {
    FileEntry {
        root: PathTemplate::new("<home>/saves"),
        path: RelPath::new(name).unwrap_or_else(|e| panic!("{e}")),
        size,
        hash,
        mtime: Timestamp::now(),
    }
}

fn version(game: GameId, parent: Option<VersionId>, files: Vec<FileEntry>) -> SaveVersion {
    SaveVersion {
        id: VersionId::generate(),
        game,
        device: DeviceId::generate(),
        parent,
        size: files.iter().map(|f| f.size).sum(),
        manifest: files,
        created_at: Timestamp::now(),
        pinned: false,
    }
}

async fn commit_ok(backend: &dyn StorageBackend, v: &SaveVersion) {
    let outcome = backend
        .commit(v.clone())
        .await
        .unwrap_or_else(|e| panic!("commit failed: {e}"));
    assert_eq!(outcome, CommitOutcome::Committed);
}

/// Commits a chain of versions, each with one new blob, and returns them
/// oldest first.
async fn chain(backend: &dyn StorageBackend, game: GameId, count: usize) -> Vec<SaveVersion> {
    let mut out: Vec<SaveVersion> = Vec::new();
    for i in 0..count {
        let contents = format!("{game} save {i}");
        let hash = upload(backend, contents.as_bytes()).await;
        let parent = out.last().map(|v| v.id);
        let v = version(
            game,
            parent,
            vec![file("slot.sav", hash, contents.len() as u64)],
        );
        commit_ok(backend, &v).await;
        out.push(v);
    }
    out
}

async fn version_ids(backend: &dyn StorageBackend, game: GameId) -> Vec<VersionId> {
    backend
        .list_versions(game)
        .await
        .unwrap_or_else(|e| panic!("list_versions failed: {e}"))
        .iter()
        .map(|v| v.id)
        .collect()
}

/// Asserts two versions are equal except for `device`, which a backend may
/// set to the device it authenticated (see [`StorageBackend::commit`]).
fn assert_same(got: Option<&SaveVersion>, want: Option<&SaveVersion>) {
    let strip = |v: Option<&SaveVersion>| {
        v.map(|v| SaveVersion {
            device: DeviceId::from_uuid(uuid_nil()),
            ..v.clone()
        })
    };
    assert_eq!(strip(got), strip(want));
}

/// The all-zero UUID, used to blank out device IDs before comparing.
fn uuid_nil() -> uuid::Uuid {
    uuid::Uuid::nil()
}

/// A game with no versions has no head and an empty history.
pub async fn empty_game_has_no_history(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    assert_eq!(backend.head(game).await.ok(), Some(None));
    assert_eq!(version_ids(backend, game).await, []);
}

/// Blobs round-trip byte for byte, and `missing_blobs` reports only what is
/// not stored.
pub async fn blobs_round_trip(backend: &dyn StorageBackend) {
    let stored = hash_of(b"stored");
    let absent = hash_of(b"absent");
    assert_eq!(
        backend.missing_blobs(&[stored, absent]).await.ok(),
        Some(vec![stored, absent])
    );
    upload(backend, b"stored").await;
    assert_eq!(
        backend.missing_blobs(&[stored, absent]).await.ok(),
        Some(vec![absent])
    );
    let blob = backend
        .get_blob(stored)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(read_blob(blob).await.ok(), Some(b"stored".to_vec()));
}

/// Large blobs are streamed and round-trip intact.
pub async fn large_blobs_round_trip(backend: &dyn StorageBackend) {
    let contents: Vec<u8> = (0..5 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let hash = upload(backend, &contents).await;
    let blob = backend
        .get_blob(hash)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let back = read_blob(blob).await.unwrap_or_else(|e| panic!("{e}"));
    assert!(back == contents, "large blob changed in storage");
}

/// Uploading a blob that already exists is not an error.
pub async fn put_blob_is_idempotent(backend: &dyn StorageBackend) {
    upload(backend, b"twice").await;
    upload(backend, b"twice").await;
    assert_eq!(
        backend.missing_blobs(&[hash_of(b"twice")]).await.ok(),
        Some(vec![])
    );
}

/// A blob whose bytes do not match its hash is rejected and not stored.
pub async fn put_blob_rejects_a_hash_mismatch(backend: &dyn StorageBackend) {
    let claimed = hash_of(b"what the client said");
    let result = backend
        .put_blob(claimed, blob_from_bytes(&b"what it sent"[..]))
        .await;
    assert!(
        matches!(result, Err(Error::InvalidData(_))),
        "expected InvalidData, got {result:?}"
    );
    assert_eq!(
        backend.missing_blobs(&[claimed]).await.ok(),
        Some(vec![claimed])
    );
    let wrong_place = backend.get_blob(claimed).await;
    assert!(matches!(wrong_place, Err(Error::NotFound(_))));
}

/// Reading a blob that does not exist is `NotFound`.
pub async fn get_missing_blob_is_not_found(backend: &dyn StorageBackend) {
    let result = backend.get_blob(hash_of(b"never uploaded")).await;
    assert!(matches!(result, Err(Error::NotFound(_))));
}

/// Commits build a history, newest first, and move the head.
pub async fn commits_build_a_history(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let versions = chain(backend, game, 3).await;
    let head = backend.head(game).await.unwrap_or_else(|e| panic!("{e}"));
    assert_same(head.as_ref(), versions.last());
    let newest_first: Vec<_> = versions.iter().rev().map(|v| v.id).collect();
    assert_eq!(version_ids(backend, game).await, newest_first);
}

/// Stored versions come back exactly as committed.
pub async fn versions_round_trip(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let versions = chain(backend, game, 1).await;
    let listed = backend
        .list_versions(game)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(listed.len(), versions.len());
    for (got, want) in listed.iter().zip(&versions) {
        assert_same(Some(got), Some(want));
    }
}

/// A commit whose blobs are not all uploaded fails with `MissingBlobs`
/// listing them, and commits nothing.
pub async fn commit_requires_every_blob(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let present = upload(backend, b"present").await;
    let absent = hash_of(b"absent");
    let v = version(
        game,
        None,
        vec![file("a", present, 7), file("b", absent, 6)],
    );
    match backend.commit(v).await {
        Err(Error::MissingBlobs(missing)) => assert_eq!(missing, [absent]),
        other => panic!("expected MissingBlobs, got {other:?}"),
    }
    assert_eq!(backend.head(game).await.ok(), Some(None));
}

/// A commit based on an old head is a conflict and changes nothing.
pub async fn stale_parent_is_a_conflict(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let versions = chain(backend, game, 2).await;
    let (first, head) = (&versions[0], &versions[1]);

    let stale = version(game, Some(first.id), vec![]);
    let outcome = backend
        .commit(stale)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    match outcome {
        CommitOutcome::Conflict { head: got } => assert_same(Some(&got), Some(head)),
        other => panic!("expected a conflict, got {other:?}"),
    }

    let no_parent = version(game, None, vec![]);
    let outcome = backend
        .commit(no_parent)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    match outcome {
        CommitOutcome::Conflict { head: got } => assert_same(Some(&got), Some(head)),
        other => panic!("expected a conflict, got {other:?}"),
    }

    assert_eq!(
        backend.head(game).await.ok().flatten().map(|v| v.id),
        Some(head.id)
    );
    assert_eq!(version_ids(backend, game).await.len(), 2);
}

/// A first commit that claims a parent is invalid.
pub async fn first_commit_with_a_parent_is_invalid(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let v = version(game, Some(VersionId::generate()), vec![]);
    assert!(matches!(
        backend.commit(v).await,
        Err(Error::InvalidData(_))
    ));
    assert_eq!(backend.head(game).await.ok(), Some(None));
}

/// Games do not share history.
pub async fn games_are_independent(backend: &dyn StorageBackend) {
    let (a, b) = (GameId::generate(), GameId::generate());
    chain(backend, a, 2).await;
    assert_eq!(backend.head(b).await.ok(), Some(None));
    chain(backend, b, 1).await;
    assert_eq!(version_ids(backend, a).await.len(), 2);
    assert_eq!(version_ids(backend, b).await.len(), 1);
}

/// Pinning is stored, and reported in the history.
pub async fn pinning_is_stored(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let versions = chain(backend, game, 2).await;
    let first = versions[0].id;
    let pinned = |list: Vec<SaveVersion>| list.iter().find(|v| v.id == first).map(|v| v.pinned);

    backend
        .set_pinned(game, first, true)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        pinned(backend.list_versions(game).await.unwrap_or_default()),
        Some(true)
    );
    backend
        .set_pinned(game, first, false)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        pinned(backend.list_versions(game).await.unwrap_or_default()),
        Some(false)
    );

    let missing = backend.set_pinned(game, VersionId::generate(), true).await;
    assert!(matches!(missing, Err(Error::NotFound(_))));
}

/// Deleting refuses pinned versions and the head, and reports unknown ones.
pub async fn delete_version_follows_the_rules(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let versions = chain(backend, game, 3).await;
    let (oldest, middle, head) = (&versions[0], &versions[1], &versions[2]);

    backend
        .set_pinned(game, oldest.id, true)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let pinned = backend.delete_version(game, oldest.id).await;
    assert!(matches!(pinned, Err(Error::NotAllowed(_))));
    let is_head = backend.delete_version(game, head.id).await;
    assert!(matches!(is_head, Err(Error::NotAllowed(_))));
    let unknown = backend.delete_version(game, VersionId::generate()).await;
    assert!(matches!(unknown, Err(Error::NotFound(_))));

    backend
        .delete_version(game, middle.id)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(version_ids(backend, game).await, [head.id, oldest.id]);
    assert_eq!(
        backend.head(game).await.ok().flatten().map(|v| v.id),
        Some(head.id)
    );
}

/// Blob cleanup removes only blobs no version refers to.
pub async fn unreferenced_blobs_are_removed(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let versions = chain(backend, game, 3).await;
    let stray = upload(backend, b"uploaded but never committed").await;
    let count = |r: crate::Result<u64>| r.unwrap_or_else(|e| panic!("{e}"));

    assert_eq!(count(backend.remove_unreferenced_blobs().await), 1);
    assert_eq!(
        backend.missing_blobs(&[stray]).await.ok(),
        Some(vec![stray])
    );

    backend
        .delete_version(game, versions[0].id)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(count(backend.remove_unreferenced_blobs().await), 1);

    for v in &versions[1..] {
        let hash = v.manifest[0].hash;
        assert!(
            backend.get_blob(hash).await.is_ok(),
            "a referenced blob was removed"
        );
    }
    assert_eq!(count(backend.remove_unreferenced_blobs().await), 0);
}

/// A blob shared by two versions survives deleting one of them.
pub async fn shared_blobs_survive_cleanup(backend: &dyn StorageBackend) {
    let game = GameId::generate();
    let shared = upload(backend, b"shared").await;
    let first = version(game, None, vec![file("a", shared, 6)]);
    commit_ok(backend, &first).await;
    let second = version(game, Some(first.id), vec![file("a", shared, 6)]);
    commit_ok(backend, &second).await;
    backend
        .delete_version(game, first.id)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    backend
        .remove_unreferenced_blobs()
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(backend.get_blob(shared).await.is_ok());
}

/// Generates one `#[tokio::test]` per conformance check for a backend.
///
/// `$make` is a function returning `(backend, guard)`; see the
/// [module documentation](crate::testing::conformance).
#[macro_export]
macro_rules! storage_conformance {
    (async $make:path) => {
        $crate::storage_conformance!(@tests (async $make);
            empty_game_has_no_history,
            blobs_round_trip,
            large_blobs_round_trip,
            put_blob_is_idempotent,
            put_blob_rejects_a_hash_mismatch,
            get_missing_blob_is_not_found,
            commits_build_a_history,
            versions_round_trip,
            commit_requires_every_blob,
            stale_parent_is_a_conflict,
            first_commit_with_a_parent_is_invalid,
            games_are_independent,
            pinning_is_stored,
            delete_version_follows_the_rules,
            unreferenced_blobs_are_removed,
            shared_blobs_survive_cleanup,
        );
    };
    ($make:path) => {
        $crate::storage_conformance!(@tests ($make);
            empty_game_has_no_history,
            blobs_round_trip,
            large_blobs_round_trip,
            put_blob_is_idempotent,
            put_blob_rejects_a_hash_mismatch,
            get_missing_blob_is_not_found,
            commits_build_a_history,
            versions_round_trip,
            commit_requires_every_blob,
            stale_parent_is_a_conflict,
            first_commit_with_a_parent_is_invalid,
            games_are_independent,
            pinning_is_stored,
            delete_version_follows_the_rules,
            unreferenced_blobs_are_removed,
            shared_blobs_survive_cleanup,
        );
    };
    (@tests (async $make:path); $($check:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $check() {
                let (backend, _guard) = $make().await;
                $crate::testing::conformance::$check(&backend).await;
            }
        )*
    };
    (@tests ($make:path); $($check:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $check() {
                let (backend, _guard) = $make();
                $crate::testing::conformance::$check(&backend).await;
            }
        )*
    };
}

//! Fake modules registered in a `Registry`, talking through the `EventBus`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use firekeeper_core::testing::{
    FakeCatalog, FakeLocator, FakeRunner, FakeStorage, blob_from_bytes, hash_of, read_blob,
};
use firekeeper_core::*;

fn game() -> Game {
    Game {
        id: GameId::generate(),
        title: "Test Game".into(),
        kind: GameKind::Native,
        save_spec: None,
        cover: None,
        created_at: Timestamp::now(),
    }
}

fn install(game: &Game) -> Install {
    Install {
        game: game.id,
        device: DeviceId::generate(),
        root: PathBuf::from("game-root"),
        launch: LaunchSpec {
            executable: PathBuf::from("game-root").join("game"),
            args: vec![],
            env: Default::default(),
            working_dir: None,
            runner: RunnerConfig::Native,
        },
        rom: None,
        version: None,
    }
}

fn manual_spec(path: &str) -> SaveSpec {
    SaveSpec {
        source: SaveSource::Manual,
        paths: vec![PathTemplate::new(path)],
        include: vec![],
        exclude: vec![],
        registry: vec![],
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

fn file(hash: Hash, size: u64) -> FileEntry {
    FileEntry {
        root: PathTemplate::new("<home>/saves"),
        path: RelPath::new("slot1.sav").unwrap(),
        size,
        hash,
        mtime: Timestamp::now(),
    }
}

#[test]
fn registry_rejects_duplicate_ids_and_keeps_order() {
    let mut registry = Registry::new();
    registry
        .register_locator(Arc::new(FakeLocator::new("first", None)))
        .unwrap();
    registry
        .register_locator(Arc::new(FakeLocator::new("second", None)))
        .unwrap();
    let duplicate = registry.register_locator(Arc::new(FakeLocator::new("first", None)));
    assert!(matches!(duplicate, Err(Error::DuplicateId(id)) if id == "first"));

    let ids: Vec<_> = registry.locators().iter().map(|l| l.id()).collect();
    assert_eq!(ids, ["first", "second"]);
    assert!(registry.locator("second").is_some());
    assert!(registry.locator("missing").is_none());
}

#[test]
fn detection_takes_the_first_locator_that_answers() {
    let mut registry = Registry::new();
    registry
        .register_locator(Arc::new(FakeLocator::new("knows-nothing", None)))
        .unwrap();
    registry
        .register_locator(Arc::new(FakeLocator::new(
            "manual",
            Some(manual_spec("<home>/saves")),
        )))
        .unwrap();

    let game = game();
    let install = install(&game);
    let (locator, spec) = registry
        .locators()
        .iter()
        .find_map(|l| l.detect(&game, &install).map(|s| (l.id(), s)))
        .unwrap();
    assert_eq!(locator, "manual");

    let ctx = PathContext::new().with("home", PathBuf::from("home-dir"));
    let resolved = registry
        .locator("manual")
        .unwrap()
        .resolve(&spec, &ctx)
        .unwrap();
    assert_eq!(resolved, [PathBuf::from("home-dir").join("saves")]);
}

#[tokio::test]
async fn storage_detects_conflicts_and_missing_blobs() {
    let storage = FakeStorage::new();
    let game = GameId::generate();
    let hash = hash_of(b"save");

    // Committing before the blob is uploaded fails.
    let first = version(game, None, vec![file(hash, 4)]);
    assert!(storage.commit(first.clone()).await.is_err());

    assert_eq!(storage.missing_blobs(&[hash]).await.unwrap(), [hash]);
    storage
        .put_blob(hash, blob_from_bytes(*b"save"))
        .await
        .unwrap();
    assert!(storage.missing_blobs(&[hash]).await.unwrap().is_empty());
    assert_eq!(
        read_blob(storage.get_blob(hash).await.unwrap())
            .await
            .unwrap(),
        b"save"
    );

    assert_eq!(
        storage.commit(first.clone()).await.unwrap(),
        CommitOutcome::Committed
    );

    // Two devices both build on `first`. The second one to commit conflicts.
    let a = version(game, Some(first.id), vec![]);
    let b = version(game, Some(first.id), vec![]);
    assert_eq!(
        storage.commit(a.clone()).await.unwrap(),
        CommitOutcome::Committed
    );
    assert_eq!(
        storage.commit(b).await.unwrap(),
        CommitOutcome::Conflict { head: a.clone() }
    );

    assert_eq!(storage.head(game).await.unwrap(), Some(a.clone()));
    let ids: Vec<_> = storage
        .list_versions(game)
        .await
        .unwrap()
        .iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(ids, [a.id, first.id]);
}

#[tokio::test]
async fn storage_rejects_blobs_whose_bytes_do_not_match_the_hash() {
    let storage = FakeStorage::new();
    let claimed = hash_of(b"what the client said");
    let result = storage
        .put_blob(claimed, blob_from_bytes(*b"what it sent"))
        .await;
    assert!(matches!(result, Err(Error::InvalidData(_))));
    assert_eq!(
        storage.blob_count(),
        0,
        "a rejected blob must not be stored"
    );
}

/// Builds a game with three versions, oldest first, each with its own blob.
async fn three_versions(storage: &FakeStorage) -> (GameId, [SaveVersion; 3]) {
    let game = GameId::generate();
    let mut parent = None;
    let mut out = Vec::new();
    for contents in [&b"one"[..], b"two", b"three"] {
        let hash = hash_of(contents);
        storage
            .put_blob(hash, blob_from_bytes(contents))
            .await
            .unwrap();
        let v = version(game, parent, vec![file(hash, contents.len() as u64)]);
        assert_eq!(
            storage.commit(v.clone()).await.unwrap(),
            CommitOutcome::Committed
        );
        parent = Some(v.id);
        out.push(v);
    }
    (game, out.try_into().unwrap())
}

#[tokio::test]
async fn pinned_versions_and_the_head_cannot_be_deleted() {
    let storage = FakeStorage::new();
    let (game, [oldest, middle, head]) = three_versions(&storage).await;

    storage.set_pinned(game, oldest.id, true).await.unwrap();
    let pinned = storage.delete_version(game, oldest.id).await;
    assert!(matches!(pinned, Err(Error::NotAllowed(_))));

    let is_head = storage.delete_version(game, head.id).await;
    assert!(matches!(is_head, Err(Error::NotAllowed(_))));

    // Unpinning makes it deletable again.
    storage.set_pinned(game, oldest.id, false).await.unwrap();
    storage.delete_version(game, oldest.id).await.unwrap();
    storage.delete_version(game, middle.id).await.unwrap();

    let left: Vec<_> = storage
        .list_versions(game)
        .await
        .unwrap()
        .iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(left, [head.id]);
    assert_eq!(storage.head(game).await.unwrap().unwrap().id, head.id);
}

#[tokio::test]
async fn pin_and_delete_report_missing_versions() {
    let storage = FakeStorage::new();
    let (game, _) = three_versions(&storage).await;
    let unknown = VersionId::generate();
    assert!(matches!(
        storage.set_pinned(game, unknown, true).await,
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        storage.delete_version(game, unknown).await,
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        storage.delete_version(GameId::generate(), unknown).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn unreferenced_blobs_are_removed_and_referenced_ones_kept() {
    let storage = FakeStorage::new();
    let (game, [oldest, _, head]) = three_versions(&storage).await;
    assert_eq!(storage.blob_count(), 3);

    // Nothing to remove while every blob is in use.
    assert_eq!(storage.remove_unreferenced_blobs().await.unwrap(), 0);

    storage.delete_version(game, oldest.id).await.unwrap();
    assert_eq!(storage.remove_unreferenced_blobs().await.unwrap(), 1);
    assert_eq!(storage.blob_count(), 2);

    // The head's blob is still readable.
    let head_hash = head.manifest[0].hash;
    let bytes = read_blob(storage.get_blob(head_hash).await.unwrap())
        .await
        .unwrap();
    assert_eq!(bytes, b"three");
    // The removed one is gone.
    let gone = storage.get_blob(oldest.manifest[0].hash).await;
    assert!(matches!(gone, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn catalog_fake_returns_configured_release() {
    let entry: CatalogEntry = serde_json::from_value(serde_json::json!({
        "id": "demo", "title": "Demo", "type": "port",
        "repo": { "host": "github", "owner": "o", "name": "demo" },
        "assets": {}
    }))
    .unwrap();
    let release = Release {
        tag: "v1".into(),
        published_at: None,
        assets: vec![],
    };
    let catalog = FakeCatalog::new(
        vec![entry.clone()],
        HashMap::from([("demo".to_owned(), release.clone())]),
    );
    assert_eq!(
        catalog.entries().await.unwrap(),
        std::slice::from_ref(&entry)
    );
    assert_eq!(catalog.latest_release(&entry).await.unwrap(), release);
}

/// A play session. The launcher does the work directly (launch, wait,
/// upload, commit) using modules it finds in the registry, and publishes an
/// event after each step. A separate listener, standing in for the UI, sees
/// every event in order. Nothing in the session depends on the listener:
/// events are notifications only.
#[tokio::test]
async fn events_flow_between_modules() {
    let storage = Arc::new(FakeStorage::new());
    let runner = Arc::new(FakeRunner::new(Some(0)));
    let mut registry = Registry::new();
    registry.register_storage(storage.clone()).unwrap();
    registry.register_runner(runner.clone()).unwrap();
    let bus = EventBus::new();

    // The UI listener collects events until the sync has finished.
    let mut ui_events = bus.subscribe();
    let ui = tokio::spawn(async move {
        let mut seen = Vec::new();
        loop {
            let event = ui_events.recv().await.unwrap();
            let done = matches!(event, Event::SyncFinished { .. });
            seen.push(event);
            if done {
                return seen;
            }
        }
    });

    // The launcher side.
    let game = game();
    let install = install(&game);
    let running = registry
        .runner("fake")
        .unwrap()
        .launch(&install.launch)
        .unwrap();
    bus.publish(Event::GameStarted {
        game: game.id,
        device: install.device,
    });
    let exit = running.wait().await.unwrap();
    assert_eq!(exit.code, Some(0));
    bus.publish(Event::GameExited {
        game: game.id,
        exit,
    });

    // Upload and commit directly, then announce the result.
    let backend = registry.storage("fake").unwrap();
    let hash = hash_of(b"progress");
    backend
        .put_blob(hash, blob_from_bytes(*b"progress"))
        .await
        .unwrap();
    let new = version(game.id, None, vec![file(hash, 8)]);
    let result = match backend.commit(new.clone()).await.unwrap() {
        CommitOutcome::Committed => SyncResult::Uploaded { version: new.id },
        CommitOutcome::Conflict { head } => SyncResult::Conflict { head: head.id },
    };
    bus.publish(Event::SyncFinished {
        game: game.id,
        result,
    });

    // The UI saw the whole session, in order.
    let seen = ui.await.unwrap();
    assert_eq!(seen.len(), 3);
    assert!(matches!(seen[0], Event::GameStarted { .. }));
    assert!(matches!(seen[1], Event::GameExited { .. }));
    let Event::SyncFinished {
        game: synced,
        result: SyncResult::Uploaded { version },
    } = &seen[2]
    else {
        panic!("expected SyncFinished(Uploaded), got {:?}", seen[2]);
    };
    assert_eq!(*synced, game.id);
    assert_eq!(*version, new.id);
    assert_eq!(storage.head(game.id).await.unwrap().unwrap().id, new.id);
    assert_eq!(runner.launches(), [install.launch]);
}

/// The launcher's work does not depend on anyone listening.
#[tokio::test]
async fn publishing_with_no_listeners_is_harmless() {
    let bus = EventBus::new();
    bus.publish(Event::SaveChanged {
        game: GameId::generate(),
    });
    // A subscriber that joins later does not see earlier events.
    let mut late = bus.subscribe();
    assert!(late.try_recv().is_err());
}

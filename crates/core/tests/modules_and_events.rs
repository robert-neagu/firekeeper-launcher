//! Fake modules registered in a `Registry`, talking through the `EventBus`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use firekeeper_core::testing::{
    FakeCatalog, FakeLocator, FakeRunner, FakeStorage, blob_from_bytes, read_blob,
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
    let hash = Hash::from_bytes([1; 32]);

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

/// A play session: the runner launches the game, a "sync module" hears that
/// the game exited, uploads a save through the storage backend it finds in
/// the registry, and announces the result on the bus.
#[tokio::test]
async fn events_flow_between_modules() {
    let storage = Arc::new(FakeStorage::new());
    let runner = Arc::new(FakeRunner::new(Some(0)));
    let mut registry = Registry::new();
    registry.register_storage(storage.clone()).unwrap();
    registry.register_runner(runner.clone()).unwrap();
    let registry = Arc::new(registry);
    let bus = EventBus::new();

    // The sync module only knows the registry and the bus.
    let mut sync_events = bus.subscribe();
    let sync_bus = bus.clone();
    let sync_registry = registry.clone();
    let sync_module = tokio::spawn(async move {
        loop {
            let event = sync_events.recv().await.unwrap();
            if let Event::GameExited { game, .. } = event {
                let storage = sync_registry.storage("fake").unwrap();
                let hash = Hash::from_bytes([9; 32]);
                storage
                    .put_blob(hash, blob_from_bytes(*b"progress"))
                    .await
                    .unwrap();
                let new = version(game, None, vec![file(hash, 8)]);
                let result = match storage.commit(new.clone()).await.unwrap() {
                    CommitOutcome::Committed => SyncResult::Uploaded { version: new.id },
                    CommitOutcome::Conflict { head } => SyncResult::Conflict { head: head.id },
                };
                sync_bus.publish(Event::SyncFinished { game, result });
                return;
            }
        }
    });

    // The launcher side.
    let mut ui_events = bus.subscribe();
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

    sync_module.await.unwrap();

    // The UI saw the whole session, in order.
    let mut seen = Vec::new();
    while let Ok(event) = ui_events.try_recv() {
        seen.push(event);
    }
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
    assert_eq!(storage.head(game.id).await.unwrap().unwrap().id, *version);
    assert_eq!(storage.blob_count(), 1);
    assert_eq!(runner.launches(), [install.launch]);
}

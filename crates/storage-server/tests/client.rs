//! Client behaviour beyond the conformance suite: pairing, revoked tokens,
//! the recorded device, and unreachable servers.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::TestServer;
use firekeeper_core::testing::{blob_from_bytes, hash_of};
use firekeeper_core::{
    CommitOutcome, DeviceId, Error, FileEntry, GameId, Os, PathTemplate, RelPath, SaveVersion,
    StorageBackend, Timestamp, VersionId,
};
use firekeeper_storage_server::{ClientError, ServerStorage, pair};

fn is_unauthorized(err: &Error) -> bool {
    matches!(err, Error::Other(inner) if matches!(inner.downcast_ref::<ClientError>(), Some(ClientError::Unauthorized)))
}

#[tokio::test]
async fn a_wrong_pairing_code_is_refused() {
    let server = TestServer::start().await;
    let code = server.code().await;
    let wrong = if code == "000000" { "000001" } else { "000000" };
    let err = pair(&server.url, wrong, "deck", Os::Linux)
        .await
        .unwrap_err();
    assert!(is_unauthorized(&err), "got {err:?}");
}

#[tokio::test]
async fn a_revoked_device_is_told_to_pair_again() {
    let server = TestServer::start().await;
    let (storage, device_id, _) = server.device("deck").await;
    assert!(storage.head(GameId::generate()).await.is_ok());

    let revoked = reqwest::Client::new()
        .delete(format!("{}/api/v1/devices/{device_id}", server.url))
        .bearer_auth(&server.session)
        .send()
        .await
        .unwrap();
    assert!(revoked.status().is_success());

    let err = storage.head(GameId::generate()).await.unwrap_err();
    assert!(is_unauthorized(&err), "got {err:?}");
}

#[tokio::test]
async fn the_server_records_the_paired_device() {
    let server = TestServer::start().await;
    let (storage, device_id, _) = server.device("deck").await;
    let hash = hash_of(b"save");
    storage
        .put_blob(hash, blob_from_bytes(*b"save"))
        .await
        .unwrap();
    let game = GameId::generate();
    let version = SaveVersion {
        id: VersionId::generate(),
        game,
        device: DeviceId::generate(),
        parent: None,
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
    };
    assert_eq!(
        storage.commit(version).await.unwrap(),
        CommitOutcome::Committed
    );
    let head = storage.head(game).await.unwrap().unwrap();
    assert_eq!(head.device.to_string(), device_id);
}

#[tokio::test]
async fn an_unreachable_server_is_unavailable() {
    // Nothing listens on this loopback port once the listener is dropped.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let storage = ServerStorage::new(&url, "x.y").unwrap();
    let err = storage.head(GameId::generate()).await.unwrap_err();
    assert!(matches!(err, Error::Unavailable(_)), "got {err:?}");
}

#[tokio::test]
async fn a_soft_lock_names_the_other_device_but_never_blocks() {
    let server = TestServer::start().await;
    let (pc, pc_id, _) = server.device("pc").await;
    let (deck, _, _) = server.device("deck").await;
    let game = GameId::generate();

    assert_eq!(pc.take_lock(game).await.unwrap(), None);
    let other = deck.take_lock(game).await.unwrap().unwrap();
    assert_eq!(other.device.to_string(), pc_id);
    assert_eq!(other.name.as_deref(), Some("pc"));

    // The PC's release does not drop the deck's lock.
    pc.release_lock(game).await.unwrap();
    assert!(pc.take_lock(game).await.unwrap().is_some());
    pc.release_lock(game).await.unwrap();
    assert_eq!(deck.take_lock(game).await.unwrap(), None);
}

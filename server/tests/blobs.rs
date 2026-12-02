//! How the server stores blobs on disk: zstd-compressed, served
//! uncompressed, and blobs from before compression still readable.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use firekeeper_core::testing::{blob_from_bytes, hash_of, read_blob};
use firekeeper_core::{Hash, StorageBackend};
use firekeeper_server::storage::SqliteStorage;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

async fn make() -> (SqliteStorage, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(dir.path().join("test.db"))
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let storage = SqliteStorage::new(pool, dir.path(), "owner")
        .unwrap()
        .with_grace_period(Duration::ZERO);
    (storage, dir)
}

/// `<data>/blobs/ab/cd/<hash>`, without a suffix.
fn plain_path(data: &Path, hash: &Hash) -> PathBuf {
    let hex = hash.to_hex();
    data.join("blobs")
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(hex)
}

fn zst_path(data: &Path, hash: &Hash) -> PathBuf {
    let mut path = plain_path(data, hash).into_os_string();
    path.push(".zst");
    PathBuf::from(path)
}

async fn put(storage: &SqliteStorage, bytes: &[u8]) -> Hash {
    let hash = hash_of(bytes);
    storage
        .put_blob(hash, blob_from_bytes(bytes.to_vec()))
        .await
        .unwrap();
    hash
}

#[tokio::test]
async fn blobs_are_stored_compressed_and_served_as_uploaded() {
    let (storage, dir) = make().await;
    let save: Vec<u8> = b"slot 1: level 7, 99 coins\n".repeat(40_000);
    let hash = put(&storage, &save).await;

    let stored = zst_path(dir.path(), &hash);
    let on_disk = std::fs::metadata(&stored).unwrap().len();
    assert!(on_disk * 20 < save.len() as u64, "{on_disk} bytes on disk");
    assert!(!plain_path(dir.path(), &hash).exists());
    assert_eq!(
        read_blob(storage.get_blob(hash).await.unwrap())
            .await
            .unwrap(),
        save
    );
}

#[tokio::test]
async fn awkward_contents_round_trip() {
    let (storage, _dir) = make().await;
    let zstd_magic_first = [0x28, 0xb5, 0x2f, 0xfd, 1, 2, 3].to_vec();
    let random_like: Vec<u8> = (0u32..300_000)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    for bytes in [Vec::new(), vec![0], zstd_magic_first, random_like] {
        let hash = put(&storage, &bytes).await;
        let back = read_blob(storage.get_blob(hash).await.unwrap())
            .await
            .unwrap();
        assert_eq!(back, bytes, "{} bytes", bytes.len());
    }
}

#[tokio::test]
async fn blobs_from_before_compression_are_still_served_and_cleaned_up() {
    let (storage, dir) = make().await;
    // An uncompressed blob as an older server stored it, starting with the
    // zstd magic number: it must be served as it is, not decompressed.
    let old = [0x28, 0xb5, 0x2f, 0xfd, b'o', b'l', b'd'];
    let hash = hash_of(&old);
    let path = plain_path(dir.path(), &hash);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, old).unwrap();

    assert!(storage.missing_blobs(&[hash]).await.unwrap().is_empty());
    assert_eq!(
        read_blob(storage.get_blob(hash).await.unwrap())
            .await
            .unwrap(),
        old
    );
    // Uploading it again keeps the stored copy.
    put(&storage, &old).await;
    assert!(!zst_path(dir.path(), &hash).exists());

    // Unreferenced blobs go, in either form.
    let new = put(&storage, b"new").await;
    assert_eq!(storage.remove_unreferenced_blobs().await.unwrap(), 2);
    assert!(!path.exists());
    assert!(!zst_path(dir.path(), &new).exists());
}

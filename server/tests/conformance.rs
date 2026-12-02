//! The server's SQLite storage passes the shared storage conformance suite.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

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

firekeeper_core::storage_conformance!(async make);

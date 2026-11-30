//! The local backend passes the shared storage conformance suite.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use firekeeper_storage_local::LocalStorage;
use tempfile::TempDir;

fn make() -> (LocalStorage, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let storage = LocalStorage::open(dir.path().join("store"))
        .unwrap()
        .with_grace_period(Duration::ZERO);
    (storage, dir)
}

firekeeper_core::storage_conformance!(make);

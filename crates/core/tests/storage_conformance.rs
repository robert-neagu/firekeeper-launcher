//! The fake storage passes the same conformance suite as real backends.

use firekeeper_core::testing::FakeStorage;

fn make() -> (FakeStorage, ()) {
    (FakeStorage::new(), ())
}

firekeeper_core::storage_conformance!(make);

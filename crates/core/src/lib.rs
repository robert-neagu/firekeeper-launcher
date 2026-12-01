//! Core of Firekeeper Launcher.
//!
//! This crate holds what every other Firekeeper crate builds on: the shared
//! data model (games, installs, save specs, versions), the extension-point
//! traits (`StorageBackend`, `SaveLocator`, `CatalogSource`, `Runner`), the
//! module registry, the event bus and the test fakes in `testing`.
//!
//! It depends on no other crate in the workspace. See `docs/design.md`.

mod catalog;
mod device;
mod game;
mod hash;
mod ids;
mod install;
mod save;
mod timestamp;

pub use catalog::{AssetRule, AssetRules, CatalogEntry, EntryKind, Platform, RepoHost, RepoRef};
pub use device::{Device, Os};
pub use game::{ArtworkRef, Game, GameKind};
pub use hash::{Hash, ParseHashError};
pub use ids::{DeviceId, GameId, VersionId};
pub use install::{Install, LaunchSpec, RunnerConfig};
pub use save::{
    FileEntry, Glob, PathTemplate, RegistryKey, RelPath, RelPathError, SaveSource, SaveSpec,
    SaveVersion,
};
pub use timestamp::Timestamp;

mod error;
mod events;
mod locator;
mod paths;
mod registry;
mod runner;
mod source;
mod storage;

#[cfg(feature = "testing")]
pub mod testing;

pub use error::{Error, Result};
pub use events::{Event, EventBus, EventReceiver, SyncResult};
pub use locator::{PathContext, SaveLocator};
pub use paths::{DeviceDirs, Placeholder, ResolvedPaths, TemplateError, escape_glob};
pub use registry::Registry;
pub use runner::{GameExit, Runner, RunningGame};
pub use source::{CatalogSource, Release, ReleaseAsset};
pub use storage::{BlobStream, CommitOutcome, StorageBackend};

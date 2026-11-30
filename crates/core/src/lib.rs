//! Core of Firekeeper Launcher.
//!
//! This crate holds what every other Firekeeper crate builds on: the shared
//! data model (games, installs, save specs, versions), the extension-point
//! traits (`StorageBackend`, `SaveLocator`, `CatalogSource`, `Runner`), the
//! module registry, the event bus and the test fakes in `testing`.
//!
//! It depends on no other crate in the workspace. See `docs/design.md`.

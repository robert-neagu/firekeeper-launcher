//! Save detection, snapshots, versioning and restore for Firekeeper Launcher.
//!
//! Each save locator in this crate implements
//! [`firekeeper_core::SaveLocator`] and is registered in the app's
//! [`firekeeper_core::Registry`].

pub mod filter;
#[cfg(feature = "manifest")]
pub mod manifest;
pub mod manual;
pub mod restore;
pub mod retention;
pub mod snapshot;

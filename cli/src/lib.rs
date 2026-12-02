//! The code behind the `firekeeper` command, also used by the desktop app
//! (`app/src-tauri`). This is an internal interface between the two, not a
//! stable library: it changes whenever the CLI does.

// Internal modules shared with the app; their items are documented where
// it helps, not everywhere.
#![allow(missing_docs)]

pub mod app;
pub mod commands;
pub mod config;
pub mod library;
pub mod locations;
pub mod pending;
pub mod prompt;
pub mod tokens;

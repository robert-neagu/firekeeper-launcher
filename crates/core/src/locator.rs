//! The [`SaveLocator`] extension point.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{Game, Install, Result, SaveSpec};

/// Values for path-template placeholders on one device, such as
/// `home` → `/home/deck`.
///
/// Placeholder names are stored without angle brackets. Building a context
/// for the current device is done by the path-template resolver (step 1.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathContext {
    values: BTreeMap<String, PathBuf>,
}

impl PathContext {
    /// An empty context.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a placeholder and returns the context, for chaining.
    pub fn with(mut self, placeholder: impl Into<String>, value: impl Into<PathBuf>) -> Self {
        self.set(placeholder, value);
        self
    }

    /// Sets a placeholder's value.
    pub fn set(&mut self, placeholder: impl Into<String>, value: impl Into<PathBuf>) {
        self.values.insert(placeholder.into(), value.into());
    }

    /// The value of a placeholder, if it is set on this device.
    pub fn get(&self, placeholder: &str) -> Option<&Path> {
        self.values.get(placeholder).map(PathBuf::as_path)
    }
}

/// Turns a game into concrete save paths on this device.
pub trait SaveLocator: Send + Sync {
    /// Stable ID, such as `manifest`, `manual` or `dolphin`.
    fn id(&self) -> &'static str;

    /// Suggests a save spec for a game, or `None` if this locator does not
    /// know it.
    fn detect(&self, game: &Game, install: &Install) -> Option<SaveSpec>;

    /// Resolves a spec's path templates to real paths on this device.
    fn resolve(&self, spec: &SaveSpec, ctx: &PathContext) -> Result<Vec<PathBuf>>;
}

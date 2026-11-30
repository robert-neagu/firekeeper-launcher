//! The manifest-backed [`SaveLocator`].

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use firekeeper_core::{Game, Install, PathContext, Result, SaveLocator, SaveSpec};

use super::{Manifest, ManifestMatch};

/// Finds saves by matching a game's title against the Ludusavi manifest.
///
/// Only exact matches (after normalising case, punctuation and trademark
/// symbols, or through an alias) are detected automatically. For fuzzy
/// matches, the app calls [`Manifest::lookup`] and asks the user.
pub struct ManifestLocator {
    manifest: RwLock<Arc<Manifest>>,
}

impl ManifestLocator {
    /// A locator over this manifest.
    pub fn new(manifest: Manifest) -> Self {
        Self {
            manifest: RwLock::new(Arc::new(manifest)),
        }
    }

    /// The current manifest.
    pub fn manifest(&self) -> Arc<Manifest> {
        self.manifest
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Swaps in a newer manifest, for example after a refresh.
    pub fn replace(&self, manifest: Manifest) {
        *self
            .manifest
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::new(manifest);
    }
}

impl SaveLocator for ManifestLocator {
    fn id(&self) -> &'static str {
        "manifest"
    }

    fn detect(&self, game: &Game, _install: &Install) -> Option<SaveSpec> {
        let manifest = self.manifest();
        match manifest.lookup(&game.title) {
            ManifestMatch::Exact { name } => manifest.save_spec(&name),
            ManifestMatch::Fuzzy { .. } | ManifestMatch::NoMatch => None,
        }
    }

    fn resolve(&self, spec: &SaveSpec, ctx: &PathContext) -> Result<Vec<PathBuf>> {
        let resolved = spec.resolve_paths(ctx);
        for (template, err) in &resolved.invalid {
            tracing::warn!(%template, %err, "skipping a manifest path that cannot be resolved");
        }
        Ok(resolved.paths)
    }
}

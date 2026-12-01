//! Save locations chosen by the user.

use std::path::{Path, PathBuf};

use firekeeper_core::{
    Game, Glob, Install, PathContext, PathTemplate, Result, SaveLocator, SaveSource, SaveSpec,
    TemplateError,
};

use crate::filter::{PatternError, SaveFilter};

/// Why a selection could not become a save spec.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ManualError {
    /// Nothing was selected.
    #[error("no folders or files were selected")]
    NothingSelected,
    /// A selected path cannot be stored as a template.
    #[error(transparent)]
    Template(#[from] TemplateError),
    /// An include or exclude pattern is invalid.
    #[error(transparent)]
    Pattern(#[from] PatternError),
}

/// Builds a save spec from folders or files the user picked.
///
/// Each path is stored as a portable template (see
/// [`PathTemplate::from_path`]), so `/home/deck/.local/share/Game` becomes
/// `<xdgData>/Game` and works on other devices. Paths inside another picked
/// folder, and duplicates, are dropped. Patterns are checked here so a bad
/// one is reported while the user is still choosing.
pub fn spec_from_selection(
    selection: &[PathBuf],
    include: &[Glob],
    exclude: &[Glob],
    ctx: &PathContext,
) -> Result<SaveSpec, ManualError> {
    SaveFilter::new(include, exclude)?;
    let kept = drop_nested(selection);
    if kept.is_empty() {
        return Err(ManualError::NothingSelected);
    }
    let paths = kept
        .into_iter()
        .map(|path| PathTemplate::from_path(path, ctx))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SaveSpec {
        source: SaveSource::Manual,
        paths,
        include: include.to_vec(),
        exclude: exclude.to_vec(),
        registry: vec![],
    })
}

/// Keeps paths in their original order, without duplicates or paths that are
/// inside another selected path.
fn drop_nested(selection: &[PathBuf]) -> Vec<&Path> {
    let mut kept: Vec<&Path> = Vec::new();
    for (i, path) in selection.iter().enumerate() {
        let covered = selection.iter().enumerate().any(|(j, other)| {
            // Inside another path, or a duplicate of an earlier one.
            (path != other && path.starts_with(other)) || (path == other && j < i)
        });
        if !covered {
            kept.push(path);
        }
    }
    kept
}

/// The locator for user-chosen save locations.
///
/// It never detects anything on its own: manual specs are built with
/// [`spec_from_selection`] when the user picks folders. It resolves them like
/// any other spec.
#[derive(Debug, Default)]
pub struct ManualLocator;

impl ManualLocator {
    /// A new manual locator.
    pub fn new() -> Self {
        Self
    }
}

impl SaveLocator for ManualLocator {
    fn id(&self) -> &'static str {
        "manual"
    }

    fn detect(&self, _game: &Game, _install: &Install) -> Option<SaveSpec> {
        None
    }

    fn resolve(&self, spec: &SaveSpec, ctx: &PathContext) -> Result<Vec<PathBuf>> {
        let resolved = spec.resolve_paths(ctx);
        for (template, err) in &resolved.invalid {
            tracing::warn!(%template, %err, "skipping a manual path that cannot be resolved");
        }
        Ok(resolved.paths)
    }
}

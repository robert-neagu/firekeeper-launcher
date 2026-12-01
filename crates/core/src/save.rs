//! Save specifications, versions and file manifests.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{DeviceId, GameId, Hash, Timestamp, VersionId};

/// A portable path with placeholders, such as `<winDocuments>/EA Games/The Sims 2`.
///
/// Templates are stored and synced as written and resolved to a real path on
/// each device (see step 1.1, path templates). Separators are always `/`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PathTemplate(String);

impl PathTemplate {
    /// Wraps a template string. It is not resolved or validated here.
    pub fn new(template: impl Into<String>) -> Self {
        Self(template.into())
    }

    /// The template as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PathTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A glob pattern used to include or exclude save files, such as `*.sav`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Glob(String);

impl Glob {
    /// Wraps a pattern string. Matching is implemented by the locators.
    pub fn new(pattern: impl Into<String>) -> Self {
        Self(pattern.into())
    }

    /// The pattern as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A Windows (or Wine) registry key holding save data, such as
/// `HKEY_CURRENT_USER/Software/Developer/Game`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RegistryKey(String);

impl RegistryKey {
    /// Wraps a registry key path.
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    /// The key as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where a [`SaveSpec`] came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SaveSource {
    /// Matched in the Ludusavi manifest.
    Manifest {
        /// The game's name as it appears in the manifest.
        name: String,
    },
    /// Chosen by the user.
    Manual,
    /// Derived from an emulator profile.
    EmulatorProfile {
        /// Profile ID, such as `dolphin`.
        profile: String,
        /// How the profile identifies this game (ROM file name, game ID, title ID).
        game_key: String,
    },
}

/// Where a game's saves live, written portably so every device can use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveSpec {
    /// Where this spec came from.
    pub source: SaveSource,
    /// Folders or files that hold saves.
    pub paths: Vec<PathTemplate>,
    /// If not empty, only files matching one of these patterns are synced.
    #[serde(default)]
    pub include: Vec<Glob>,
    /// Files matching any of these patterns are never synced.
    #[serde(default)]
    pub exclude: Vec<Glob>,
    /// Registry keys that hold saves (Windows and Wine only).
    #[serde(default)]
    pub registry: Vec<RegistryKey>,
}

/// Error returned when a string is not a safe relative path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid relative path {path:?}: {reason}")]
pub struct RelPathError {
    path: String,
    reason: &'static str,
}

/// A relative path inside a save folder, always using `/` as separator.
///
/// Validation guarantees the path cannot escape the folder it is joined to:
/// it is not empty, not absolute, has no empty, `.` or `..` components, no
/// backslashes, no NUL bytes and does not start with a drive letter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RelPath(String);

impl RelPath {
    /// Validates and wraps a relative path.
    pub fn new(path: impl Into<String>) -> Result<Self, RelPathError> {
        let path = path.into();
        match Self::check(&path) {
            Ok(()) => Ok(Self(path)),
            Err(reason) => Err(RelPathError { path, reason }),
        }
    }

    fn check(path: &str) -> Result<(), &'static str> {
        if path.is_empty() {
            return Err("path is empty");
        }
        if path.starts_with('/') {
            return Err("path is absolute");
        }
        if path.contains('\\') {
            return Err("backslashes are not allowed");
        }
        if path.contains('\0') {
            return Err("NUL bytes are not allowed");
        }
        let first = path.split('/').next().unwrap_or_default();
        if first.len() == 2 && first.ends_with(':') && first.as_bytes()[0].is_ascii_alphabetic() {
            return Err("path starts with a drive letter");
        }
        for component in path.split('/') {
            match component {
                "" => return Err("path has an empty component"),
                "." | ".." => return Err("`.` and `..` components are not allowed"),
                _ => {}
            }
        }
        Ok(())
    }

    /// The path as written, with `/` separators.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path's components, in order.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }

    /// Joins this path onto `base`, one component at a time, using the
    /// platform's separator.
    pub fn to_path_under(&self, base: &Path) -> PathBuf {
        let mut out = base.to_path_buf();
        out.extend(self.components());
        out
    }
}

impl TryFrom<String> for RelPath {
    type Error = RelPathError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<RelPath> for String {
    fn from(value: RelPath) -> Self {
        value.0
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One file in a save version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// The folder this file was found under, as a template: a spec path, the
    /// part of a spec path before its first glob, or the parent folder of a
    /// spec path that names a single file. Always a folder.
    pub root: PathTemplate,
    /// Path of the file relative to `root`. Restore writes the file to
    /// `resolve(root)/path`.
    pub path: RelPath,
    /// Size in bytes.
    pub size: u64,
    /// BLAKE3 hash of the contents.
    pub hash: Hash,
    /// Last modification time on the device that made the version.
    pub mtime: Timestamp,
}

/// One uploaded snapshot of a game's saves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveVersion {
    /// This version's ID.
    pub id: VersionId,
    /// The game it belongs to.
    pub game: GameId,
    /// The device that made it.
    pub device: DeviceId,
    /// The version it was based on. A new version whose parent is not the
    /// current head is a conflict.
    pub parent: Option<VersionId>,
    /// Every file in the snapshot.
    pub manifest: Vec<FileEntry>,
    /// Total size of all files in bytes.
    pub size: u64,
    /// When the version was made.
    pub created_at: Timestamp,
    /// Pinned versions are never removed by retention.
    #[serde(default)]
    pub pinned: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_relative_paths() {
        for ok in [
            "save.dat",
            "slot 1/save.dat",
            "profiles/a:b.cfg",
            ".hidden/x",
        ] {
            assert!(RelPath::new(ok).is_ok(), "{ok} should be valid");
        }
    }

    #[test]
    fn rejects_paths_that_could_escape() {
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a/./b",
            "a//b",
            "a/",
            "C:",
            "c:/x",
            "a\\b",
            "a\0b",
        ] {
            assert!(RelPath::new(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn rel_path_rejected_when_deserializing() {
        assert!(serde_json::from_str::<RelPath>("\"../secret\"").is_err());
    }

    #[test]
    fn joins_with_platform_separator() {
        let rel = RelPath::new("slot1/save.dat").unwrap();
        let base = Path::new("saves");
        assert_eq!(rel.to_path_under(base), base.join("slot1").join("save.dat"));
    }

    #[test]
    fn save_spec_optional_lists_default_to_empty() {
        let json = r#"{"source":{"type":"manual"},"paths":["<home>/.game"]}"#;
        let spec: SaveSpec = serde_json::from_str(json).unwrap();
        assert!(spec.include.is_empty() && spec.exclude.is_empty() && spec.registry.is_empty());
        assert_eq!(spec.source, SaveSource::Manual);
    }
}

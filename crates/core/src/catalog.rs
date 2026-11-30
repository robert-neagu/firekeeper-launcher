//! Catalog entries.
//!
//! These types mirror one entry of the catalog JSON format described in
//! `docs/design.md`. The JSON schema and its validator come in step 4.1.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{Glob, PathTemplate, RelPath};

/// Where a project's source and releases are hosted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepoHost {
    /// github.com
    Github,
    /// gitlab.com
    Gitlab,
}

/// A repository on a [`RepoHost`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoRef {
    /// The host.
    pub host: RepoHost,
    /// User or organisation that owns the repo.
    pub owner: String,
    /// Repository name.
    pub name: String,
}

/// A platform key in a catalog entry, such as `linux-x86_64`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Platform(String);

impl Platform {
    /// Wraps a platform key.
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    /// The platform this program was built for, as `<os>-<arch>`.
    pub fn current() -> Self {
        Self(format!(
            "{}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    }

    /// The key as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How to pick and run a release asset on one platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRule {
    /// Pattern the release asset's file name must match.
    #[serde(rename = "match")]
    pub pattern: Glob,
    /// Executable inside the unpacked asset, relative to the install folder.
    ///
    /// Catalogs are untrusted, so this is a [`RelPath`]: an entry that tries
    /// to point outside the install folder fails to parse.
    pub exec: RelPath,
}

/// Asset rules for each supported platform.
pub type AssetRules = BTreeMap<Platform, AssetRule>;

/// What kind of project an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// A static recompilation of a console game.
    Recomp,
    /// A decompilation of a console game, rebuilt as a native PC program.
    Decomp,
    /// A source port of a PC game.
    Port,
    /// An original game.
    Game,
    /// A tool or utility.
    Tool,
    /// Anything else, including kinds added by newer catalogs.
    #[serde(other)]
    Other,
}

/// One installable entry in a catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    /// Stable ID, unique within the catalog, such as `zelda64recomp`.
    pub id: String,
    /// Display title.
    pub title: String,
    /// What kind of project this is.
    #[serde(rename = "type")]
    pub kind: EntryKind,
    /// Where its releases come from.
    pub repo: RepoRef,
    /// Which release asset to use on each platform.
    pub assets: AssetRules,
    /// Files the user must supply themselves, described for humans.
    #[serde(default)]
    pub requires_user_files: Vec<String>,
    /// Save paths, as hints for save detection.
    #[serde(default)]
    pub saves: Vec<PathTemplate>,
    /// Free-form tags for search.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Project home page.
    pub homepage: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_design_doc_example() {
        let json = r#"{
          "id": "zelda64recomp",
          "title": "Zelda 64: Recompiled",
          "type": "recomp",
          "repo": { "host": "github", "owner": "Zelda64Recomp", "name": "Zelda64Recomp" },
          "assets": {
            "linux-x86_64": { "match": "*Linux*.zip", "exec": "Zelda64Recompiled" },
            "windows-x86_64": { "match": "*Windows*.zip", "exec": "Zelda64Recompiled.exe" }
          },
          "requires_user_files": ["Original game ROM, supplied by the user"],
          "saves": ["<root>/saves"],
          "tags": ["n64", "zelda"],
          "homepage": "https://github.com/Zelda64Recomp/Zelda64Recomp"
        }"#;
        let entry: CatalogEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.kind, EntryKind::Recomp);
        assert_eq!(entry.repo.host, RepoHost::Github);
        let linux = &entry.assets[&Platform::new("linux-x86_64")];
        assert_eq!(linux.pattern.as_str(), "*Linux*.zip");
        assert_eq!(entry.saves[0].as_str(), "<root>/saves");
    }

    #[test]
    fn rejects_exec_paths_outside_the_install_folder() {
        for exec in [
            "../../bin/sh",
            "/usr/bin/sh",
            "C:/Windows/system32/cmd.exe",
            "bin\\sh",
        ] {
            let json = serde_json::json!({ "match": "*.zip", "exec": exec });
            assert!(
                serde_json::from_value::<AssetRule>(json).is_err(),
                "{exec:?} should be rejected"
            );
        }
        let ok = serde_json::json!({ "match": "*.zip", "exec": "bin/game" });
        assert!(serde_json::from_value::<AssetRule>(ok).is_ok());
    }

    #[test]
    fn reads_decomp_entries() {
        let kind: EntryKind = serde_json::from_str("\"decomp\"").unwrap();
        assert_eq!(kind, EntryKind::Decomp);
    }

    #[test]
    fn current_platform_uses_rust_names() {
        let current = Platform::current();
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(current.as_str(), "linux-x86_64");
        }
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(current.as_str(), "windows-x86_64");
        }
    }
}

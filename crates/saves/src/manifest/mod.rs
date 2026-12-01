//! The Ludusavi manifest: a community list of where games keep their saves.
//!
//! The manifest is downloaded at runtime (see [`cache`]) and never shipped,
//! because its data comes from PCGamingWiki (CC BY-NC-SA 3.0).
//!
//! This module parses it, looks games up by title, and translates an entry
//! into a [`SaveSpec`]:
//!
//! - Ludusavi's `<base>` (the install folder) becomes our `<root>`.
//! - `<storeUserId>`, `<osUserName>`, `<storeGameId>` and `<game>` become `*`,
//!   because they differ per store account or device.
//! - Paths under Ludusavi's `<root>` (a store's library folder, used for
//!   Steam Cloud's `userdata`) are skipped.
//! - Only entries tagged `save`, or not tagged at all, are kept. Entries
//!   tagged only `config` are skipped.
//! - Entries only for macOS are skipped (not supported in v1). Other `when`
//!   conditions (OS, store, bitness) are ignored: a path for another OS
//!   simply does not resolve, or does not exist, on this device.

pub mod cache;
mod locator;

use std::collections::{BTreeMap, HashMap};

use firekeeper_core::{PathTemplate, RegistryKey, SaveSource, SaveSpec};
use serde::Deserialize;

pub use locator::ManifestLocator;

/// Fuzzy matches scoring below this (Jaro-Winkler, 0 to 1) are not offered.
const FUZZY_THRESHOLD: f64 = 0.88;
/// How many fuzzy candidates a lookup returns at most.
const MAX_CANDIDATES: usize = 5;

/// Errors from reading or downloading the manifest.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ManifestError {
    /// The manifest is not valid YAML or not in the expected shape.
    #[error("could not parse the manifest: {0}")]
    Parse(String),
    /// The download failed.
    #[error("could not download the manifest: {0}")]
    Download(String),
    /// Reading or writing the cache failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The cache's info file is corrupt.
    #[error("corrupt manifest cache info: {0}")]
    CacheInfo(#[from] serde_json::Error),
}

#[derive(Deserialize)]
struct RawGame {
    #[serde(default)]
    files: Option<BTreeMap<String, Option<RawEntry>>>,
    #[serde(default)]
    registry: Option<BTreeMap<String, Option<RawEntry>>>,
    #[serde(default)]
    alias: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawEntry {
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    when: Vec<RawWhen>,
}

#[derive(Deserialize, Default)]
struct RawWhen {
    #[serde(default)]
    os: Option<String>,
}

impl RawEntry {
    /// Saves, or untagged, and not only for macOS (unsupported).
    fn is_wanted(&self) -> bool {
        let is_save = self.tags.is_empty() || self.tags.iter().any(|t| t == "save");
        let mac_only =
            !self.when.is_empty() && self.when.iter().all(|w| w.os.as_deref() == Some("mac"));
        is_save && !mac_only
    }
}

/// One game's save locations, already filtered to saves.
#[derive(Debug, Clone, Default)]
struct GameEntry {
    files: Vec<String>,
    registry: Vec<String>,
}

/// The result of looking a title up.
#[derive(Debug, Clone, PartialEq)]
pub enum ManifestMatch {
    /// The title names this manifest entry, possibly after normalising case,
    /// punctuation and trademark symbols, or through an alias.
    Exact {
        /// The entry's name in the manifest.
        name: String,
    },
    /// No exact match, but these entries look similar. The user must pick
    /// one; a fuzzy match is never applied silently.
    Fuzzy {
        /// Candidates, best first.
        candidates: Vec<Candidate>,
    },
    /// Nothing similar.
    NoMatch,
}

/// A possible match for a title.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The entry's name in the manifest.
    pub name: String,
    /// Similarity from 0 to 1.
    pub score: f64,
}

/// A parsed Ludusavi manifest.
#[derive(Debug, Clone, Default)]
pub struct Manifest {
    games: HashMap<String, GameEntry>,
    /// Alias name → real entry name.
    aliases: HashMap<String, String>,
    /// Normalised name → entry names (several entries can normalise alike).
    normalised: HashMap<String, Vec<String>>,
}

impl Manifest {
    /// Parses manifest YAML.
    pub fn parse(yaml: &str) -> Result<Self, ManifestError> {
        let raw: HashMap<String, Option<RawGame>> =
            serde_yaml_ng::from_str(yaml).map_err(|e| ManifestError::Parse(e.to_string()))?;
        let mut manifest = Manifest::default();
        for (name, game) in raw {
            let Some(game) = game else {
                manifest.add(name, GameEntry::default());
                continue;
            };
            if let Some(target) = game.alias {
                manifest
                    .normalised
                    .entry(normalise(&name))
                    .or_default()
                    .push(name.clone());
                manifest.aliases.insert(name, target);
                continue;
            }
            let entry = GameEntry {
                files: keep_saves(game.files),
                registry: keep_saves(game.registry),
            };
            manifest.add(name, entry);
        }
        for names in manifest.normalised.values_mut() {
            names.sort();
        }
        Ok(manifest)
    }

    fn add(&mut self, name: String, entry: GameEntry) {
        self.normalised
            .entry(normalise(&name))
            .or_default()
            .push(name.clone());
        self.games.insert(name, entry);
    }

    /// Number of games (not counting aliases).
    pub fn len(&self) -> usize {
        self.games.len()
    }

    /// Whether the manifest has no games.
    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }

    /// Follows an alias to the real entry name.
    fn canonical<'a>(&'a self, name: &'a str) -> &'a str {
        self.aliases.get(name).map_or(name, String::as_str)
    }

    /// Looks up a game by title.
    pub fn lookup(&self, title: &str) -> ManifestMatch {
        if self.games.contains_key(title) || self.aliases.contains_key(title) {
            return ManifestMatch::Exact {
                name: self.canonical(title).to_owned(),
            };
        }
        let wanted = normalise(title);
        if let Some(names) = self.normalised.get(&wanted) {
            let mut canonical: Vec<&str> = names.iter().map(|n| self.canonical(n)).collect();
            canonical.sort_unstable();
            canonical.dedup();
            if let [only] = canonical.as_slice() {
                return ManifestMatch::Exact {
                    name: (*only).to_owned(),
                };
            }
            // Several different games look identical once normalised.
            let candidates = canonical
                .into_iter()
                .map(|name| Candidate {
                    name: name.to_owned(),
                    score: 1.0,
                })
                .collect();
            return ManifestMatch::Fuzzy { candidates };
        }
        self.fuzzy(&wanted)
    }

    fn fuzzy(&self, wanted: &str) -> ManifestMatch {
        if wanted.is_empty() {
            return ManifestMatch::NoMatch;
        }
        let mut best: HashMap<&str, f64> = HashMap::new();
        for (normalised, names) in &self.normalised {
            let score = strsim::jaro_winkler(wanted, normalised);
            if score < FUZZY_THRESHOLD {
                continue;
            }
            for name in names {
                let slot = best.entry(self.canonical(name)).or_insert(0.0);
                *slot = slot.max(score);
            }
        }
        let mut candidates: Vec<Candidate> = best
            .into_iter()
            .map(|(name, score)| Candidate {
                name: name.to_owned(),
                score,
            })
            .collect();
        candidates.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.name.cmp(&b.name)));
        candidates.truncate(MAX_CANDIDATES);
        if candidates.is_empty() {
            ManifestMatch::NoMatch
        } else {
            ManifestMatch::Fuzzy { candidates }
        }
    }

    /// The save spec for a manifest entry, following aliases.
    ///
    /// Returns `None` if the entry does not exist or lists no save locations
    /// that Firekeeper can use.
    pub fn save_spec(&self, name: &str) -> Option<SaveSpec> {
        let name = self.canonical(name);
        let entry = self.games.get(name)?;
        let mut paths: Vec<PathTemplate> = Vec::new();
        for file in &entry.files {
            if let Some(template) = translate_path(file) {
                let template = PathTemplate::new(template);
                if !paths.contains(&template) {
                    paths.push(template);
                }
            }
        }
        let registry: Vec<RegistryKey> = entry
            .registry
            .iter()
            .map(|key| RegistryKey::new(key.replace('\\', "/")))
            .collect();
        if paths.is_empty() && registry.is_empty() {
            return None;
        }
        Some(SaveSpec {
            source: SaveSource::Manifest {
                name: name.to_owned(),
            },
            paths,
            include: vec![],
            exclude: vec![],
            registry,
        })
    }
}

/// Keeps the entries tagged `save` or not tagged at all, except those only
/// for macOS.
fn keep_saves(entries: Option<BTreeMap<String, Option<RawEntry>>>) -> Vec<String> {
    entries
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, entry)| entry.as_ref().is_none_or(RawEntry::is_wanted))
        .map(|(path, _)| path)
        .collect()
}

/// Translates a Ludusavi path into a Firekeeper template, or `None` if it
/// cannot be used.
fn translate_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    if path.starts_with("<root>") {
        // A store library folder (Steam Cloud's `userdata`), not the install
        // folder. Not something Firekeeper syncs.
        return None;
    }
    let path = path
        .replace("<base>", "<root>")
        .replace("<storeUserId>", "*")
        .replace("<osUserName>", "*")
        .replace("<storeGameId>", "*")
        .replace("<game>", "*");
    Some(path)
}

/// Normalises a title for comparison: lowercase, trademark symbols removed,
/// punctuation turned into spaces, whitespace collapsed.
pub fn normalise(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut pending_space = false;
    for ch in title.chars() {
        if matches!(ch, '™' | '®' | '©') {
            continue;
        }
        if ch.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.extend(ch.to_lowercase());
        } else {
            pending_space = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_ignores_case_punctuation_and_trademarks() {
        assert_eq!(
            normalise("Lantern Keeper™: Director's Cut"),
            "lantern keeper director s cut"
        );
        assert_eq!(normalise("  EMBER---quest  "), "ember quest");
        assert_eq!(normalise("™"), "");
    }

    #[test]
    fn translates_ludusavi_placeholders() {
        assert_eq!(translate_path("<base>/Saves"), Some("<root>/Saves".into()));
        assert_eq!(
            translate_path("<winAppData>/Studio/<storeUserId>/save.dat"),
            Some("<winAppData>/Studio/*/save.dat".into())
        );
        assert_eq!(
            translate_path("C:/Users/<osUserName>/Documents/Game"),
            Some("C:/Users/*/Documents/Game".into())
        );
        assert_eq!(
            translate_path("<home>\\Saved Games\\Game"),
            Some("<home>/Saved Games/Game".into())
        );
        assert_eq!(
            translate_path("<root>/userdata/<storeUserId>/123/remote"),
            None
        );
    }
}

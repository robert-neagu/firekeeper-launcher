//! Emulator profiles: where each emulator keeps every game's saves.
//!
//! A profile is a TOML file in `profiles/` at the repository root (built
//! in) or in the user's own profile folder. It names:
//!
//! - `roots`: where the emulator keeps its data, as path templates tried in
//!   order (`<xdgConfig>/retroarch`, a Flatpak folder, `<winAppData>/…`,
//!   `<root>` for portable installs);
//! - `[key]`: how a game is identified (ROM file name, game ID, serial,
//!   save folder number), with an example and optional shape rules;
//! - `[saves]`: one game's saves, as paths under a root that use the key;
//! - `[states]`: save states, only synced when asked for (opt-in);
//! - `[fallback]`: the whole save folder, for emulators or setups where
//!   saves cannot be split per game (shared memory cards).
//!
//! In paths, `{key}` is the game key, and filters after `|` change it:
//! `stem` (drop the file extension), `upper`, `lower`, `first4` (first four
//! characters) and `hex` (each byte as two lower-case hex digits). The
//! result is escaped, so a key such as `Game [!].sfc` is matched literally.
//!
//! [`EmulatorLocator`] implements [`firekeeper_core::SaveLocator`] for
//! emulated games.

use std::path::{Path, PathBuf};

use firekeeper_core::{
    Game, GameKind, Install, PathContext, PathTemplate, SaveLocator, SaveSource, SaveSpec,
};
use serde::Deserialize;

mod builtin {
    include!(concat!(env!("OUT_DIR"), "/builtin.rs"));
}

/// Errors from loading a profile or using it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProfileError {
    /// The TOML could not be read.
    #[error("profile {file}: {message}")]
    Parse {
        /// The profile's file name.
        file: String,
        /// What was wrong.
        message: String,
    },
    /// The profile is readable but not valid.
    #[error("profile {id}: {message}")]
    Invalid {
        /// The profile's ID.
        id: String,
        /// What was wrong.
        message: String,
    },
    /// No profile has this ID.
    #[error("no emulator profile {0:?}")]
    Unknown(String),
    /// The game key does not have the shape the profile asks for.
    #[error("{key:?} is not {description} (example: {example})")]
    BadKey {
        /// The key given.
        key: String,
        /// What the profile expects.
        description: String,
        /// The profile's example key.
        example: String,
    },
    /// Two profiles share an ID.
    #[error("two emulator profiles are called {0:?}")]
    Duplicate(String),
}

/// What characters a game key may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Charset {
    /// `0-9`, `a-f`, `A-F`.
    Hex,
    /// ASCII letters and digits.
    Alnum,
}

/// How a profile identifies a game.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeySpec {
    /// `rom_name`, `game_id`, `serial`, `save_id`, …; shown to the user.
    pub kind: String,
    /// What the key is, in words ("the disc serial").
    pub description: String,
    /// An example key.
    pub example: String,
    /// Exact length, if the key always has one.
    #[serde(default)]
    pub length: Option<usize>,
    /// Allowed characters, if limited.
    #[serde(default)]
    pub charset: Option<Charset>,
}

/// A list of paths under an emulator root.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paths {
    /// Paths relative to the root, with `/` and `{key}` placeholders.
    pub paths: Vec<String>,
}

/// One emulator's profile.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Stable ID, such as `retroarch`; stored with each emulated game.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Advice shown to the user.
    #[serde(default)]
    pub notes: Option<String>,
    /// Where the emulator keeps its data, in order of preference.
    pub roots: Vec<String>,
    /// How a game is identified.
    pub key: KeySpec,
    /// One game's saves.
    pub saves: Paths,
    /// One game's save states (opt-in).
    #[serde(default)]
    pub states: Option<Paths>,
    /// The whole save folder, when saves cannot be split per game.
    pub fallback: Paths,
}

/// What to include when building a spec from a profile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpecOptions {
    /// Also sync save states.
    pub states: bool,
    /// Sync the whole save folder instead of one game's saves.
    pub whole_folder: bool,
}

const FILTERS: [&str; 5] = ["stem", "upper", "lower", "first4", "hex"];

impl Profile {
    /// Parses and checks one profile. `file` is only used in messages.
    pub fn parse(file: &str, text: &str) -> Result<Self, ProfileError> {
        let profile: Profile = toml::from_str(text).map_err(|err| ProfileError::Parse {
            file: file.to_owned(),
            message: err.to_string(),
        })?;
        profile.validate()?;
        Ok(profile)
    }

    fn invalid(&self, message: impl Into<String>) -> ProfileError {
        ProfileError::Invalid {
            id: self.id.clone(),
            message: message.into(),
        }
    }

    fn validate(&self) -> Result<(), ProfileError> {
        let id_ok = !self.id.is_empty()
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return Err(self.invalid("the id must be lower-case letters, digits and -"));
        }
        if self.roots.is_empty() {
            return Err(self.invalid("no roots"));
        }
        for root in &self.roots {
            let first = root.split('/').next().unwrap_or_default();
            if !(first.starts_with('<') && first.ends_with('>')) {
                return Err(self.invalid(format!(
                    "root {root:?} must start with a placeholder such as <xdgData>"
                )));
            }
        }
        if self.saves.paths.is_empty() {
            return Err(self.invalid("[saves] has no paths"));
        }
        if self.fallback.paths.is_empty() {
            return Err(self.invalid("[fallback] has no paths"));
        }
        let all = self
            .saves
            .paths
            .iter()
            .chain(self.fallback.paths.iter())
            .chain(self.states.iter().flat_map(|s| s.paths.iter()));
        for path in all {
            self.check_path(path)?;
        }
        self.check_key(&self.key.example)
            .map_err(|_| self.invalid("the key example does not fit the key's own rules"))?;
        Ok(())
    }

    fn check_path(&self, path: &str) -> Result<(), ProfileError> {
        if path.is_empty() || path.starts_with('/') || path.contains('\\') {
            return Err(self.invalid(format!("path {path:?} must be relative, with /")));
        }
        if path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(self.invalid(format!("path {path:?} has an empty, . or .. part")));
        }
        let mut rest = path;
        while let Some(start) = rest.find('{') {
            let Some(end) = rest[start..].find('}') else {
                return Err(self.invalid(format!("path {path:?} has an unclosed {{")));
            };
            let inner = &rest[start + 1..start + end];
            let mut parts = inner.split('|');
            if parts.next() != Some("key") {
                return Err(self.invalid(format!("path {path:?}: only {{key}} is known")));
            }
            if let Some(bad) = parts.find(|f| !FILTERS.contains(f)) {
                return Err(self.invalid(format!(
                    "path {path:?}: unknown filter {bad:?} (known: {})",
                    FILTERS.join(", ")
                )));
            }
            rest = &rest[start + end + 1..];
        }
        Ok(())
    }

    /// Checks that `key` can identify a game for this profile. Keys never
    /// contain path separators, NUL or `..`, whatever the profile says.
    pub fn check_key(&self, key: &str) -> Result<(), ProfileError> {
        let bad = || ProfileError::BadKey {
            key: key.to_owned(),
            description: self.key.description.clone(),
            example: self.key.example.clone(),
        };
        if key.is_empty()
            || key.trim() != key
            || key.contains(['/', '\\', '\0'])
            || key == "."
            || key.contains("..")
        {
            return Err(bad());
        }
        if self.key.length.is_some_and(|n| key.chars().count() != n) {
            return Err(bad());
        }
        let fits = match self.key.charset {
            None => true,
            Some(Charset::Hex) => key.chars().all(|c| c.is_ascii_hexdigit()),
            Some(Charset::Alnum) => key.chars().all(|c| c.is_ascii_alphanumeric()),
        };
        if !fits {
            return Err(bad());
        }
        Ok(())
    }

    /// The roots as templates.
    pub fn root_templates(&self) -> Vec<PathTemplate> {
        self.roots.iter().map(PathTemplate::new).collect()
    }

    /// The roots that exist on this device as folders, in order.
    pub fn existing_roots(&self, ctx: &PathContext) -> Vec<PathTemplate> {
        self.root_templates()
            .into_iter()
            .filter(|root| root.resolve(ctx).is_ok_and(|p| p.is_dir()))
            .collect()
    }

    /// The save spec for the game `key` under `roots`.
    pub fn spec(
        &self,
        key: &str,
        roots: &[PathTemplate],
        options: SpecOptions,
    ) -> Result<SaveSpec, ProfileError> {
        self.check_key(key)?;
        let mut relative: Vec<&String> = if options.whole_folder {
            self.fallback.paths.iter().collect()
        } else {
            self.saves.paths.iter().collect()
        };
        if options.states {
            relative.extend(self.states.iter().flat_map(|s| s.paths.iter()));
        }
        let mut paths = Vec::new();
        for root in roots {
            for path in &relative {
                let path = expand(path, key);
                paths.push(PathTemplate::new(format!(
                    "{}/{path}",
                    root.as_str().trim_end_matches('/')
                )));
            }
        }
        Ok(SaveSpec {
            source: SaveSource::EmulatorProfile {
                profile: self.id.clone(),
                game_key: key.to_owned(),
            },
            paths,
            include: Vec::new(),
            exclude: Vec::new(),
            registry: Vec::new(),
        })
    }
}

/// Replaces every `{key|filters}` in `path` with the filtered, escaped key.
fn expand(path: &str, key: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..].find('}').map_or(rest.len(), |e| start + e);
        let inner = &rest[start + 1..end];
        let mut value = key.to_owned();
        for filter in inner.split('|').skip(1) {
            value = apply_filter(filter, &value);
        }
        out.push_str(&escape_glob(&value));
        rest = rest.get(end + 1..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

fn apply_filter(filter: &str, value: &str) -> String {
    match filter {
        "stem" => match value.rfind('.') {
            Some(dot) if dot > 0 => value[..dot].to_owned(),
            _ => value.to_owned(),
        },
        "upper" => value.to_uppercase(),
        "lower" => value.to_lowercase(),
        "first4" => value.chars().take(4).collect(),
        "hex" => value.bytes().map(|b| format!("{b:02x}")).collect(),
        _ => value.to_owned(),
    }
}

/// Makes glob characters in a key match only themselves.
pub fn escape_glob(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '{' | '}') {
            out.push('[');
            out.push(c);
            out.push(']');
        } else {
            out.push(c);
        }
    }
    out
}

/// A set of profiles: the built-in ones plus any loaded from a folder.
#[derive(Debug, Clone, Default)]
pub struct Profiles {
    list: Vec<Profile>,
}

impl Profiles {
    /// The profiles shipped with Firekeeper.
    pub fn builtin() -> Result<Self, ProfileError> {
        let mut profiles = Self::default();
        for (file, text) in builtin::BUILTIN {
            profiles.add(Profile::parse(file, text)?)?;
        }
        Ok(profiles)
    }

    /// Adds every `*.toml` in `dir` (missing folder: nothing). A profile
    /// with a built-in profile's ID replaces it.
    pub fn load_dir(&mut self, dir: &Path) -> Result<(), ProfileError> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Ok(());
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect();
        files.sort();
        for path in files {
            let file = path.display().to_string();
            let text = std::fs::read_to_string(&path).map_err(|err| ProfileError::Parse {
                file: file.clone(),
                message: err.to_string(),
            })?;
            let profile = Profile::parse(&file, &text)?;
            self.list.retain(|p| p.id != profile.id);
            self.list.push(profile);
        }
        Ok(())
    }

    fn add(&mut self, profile: Profile) -> Result<(), ProfileError> {
        if self.list.iter().any(|p| p.id == profile.id) {
            return Err(ProfileError::Duplicate(profile.id));
        }
        self.list.push(profile);
        Ok(())
    }

    /// Every profile.
    pub fn all(&self) -> &[Profile] {
        &self.list
    }

    /// The profile with this ID.
    pub fn get(&self, id: &str) -> Result<&Profile, ProfileError> {
        self.list
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| ProfileError::Unknown(id.to_owned()))
    }
}

/// Finds saves of emulated games through their emulator's profile.
#[derive(Debug, Clone)]
pub struct EmulatorLocator {
    profiles: Profiles,
}

impl EmulatorLocator {
    /// A locator over `profiles`.
    pub fn new(profiles: Profiles) -> Self {
        Self { profiles }
    }
}

impl SaveLocator for EmulatorLocator {
    fn id(&self) -> &'static str {
        "emulator"
    }

    /// The spec for an emulated game, over every root the profile knows
    /// (roots missing on a device are skipped when scanning).
    fn detect(&self, game: &Game, _install: &Install) -> Option<SaveSpec> {
        let GameKind::Emulated { emulator, game_key } = &game.kind else {
            return None;
        };
        let profile = self.profiles.get(emulator).ok()?;
        profile
            .spec(game_key, &profile.root_templates(), SpecOptions::default())
            .ok()
    }

    fn resolve(&self, spec: &SaveSpec, ctx: &PathContext) -> firekeeper_core::Result<Vec<PathBuf>> {
        spec.paths
            .iter()
            .filter_map(|t| match t.resolve(ctx) {
                Ok(path) => Some(Ok(path)),
                Err(firekeeper_core::TemplateError::NotAvailable(_)) => None,
                Err(err) => Some(Err(err.into())),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_escaping() {
        assert_eq!(
            expand("saves/{key|stem}.*", "Game [!].sfc"),
            "saves/Game [[]![]].*"
        );
        assert_eq!(
            expand("Wii/title/00010000/{key|first4|hex}", "RMGE01"),
            "Wii/title/00010000/524d4745"
        );
        assert_eq!(expand("{key|upper}-{key|lower}", "aB"), "AB-ab");
        assert_eq!(apply_filter("stem", ".hidden"), ".hidden");
    }

    #[test]
    fn every_builtin_profile_loads() {
        let profiles = Profiles::builtin().unwrap();
        let ids: Vec<&str> = profiles.all().iter().map(|p| p.id.as_str()).collect();
        for id in [
            "retroarch",
            "dolphin",
            "pcsx2",
            "ppsspp",
            "duckstation",
            "ryujinx",
        ] {
            assert!(ids.contains(&id), "{id} missing from {ids:?}");
        }
    }
}

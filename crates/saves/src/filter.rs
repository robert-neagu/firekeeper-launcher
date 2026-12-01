//! Include and exclude patterns for the files inside a save folder.

use firekeeper_core::Glob;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

/// A pattern that is not a valid, safe glob.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid pattern {pattern:?}: {reason}")]
pub struct PatternError {
    /// The pattern as written.
    pub pattern: String,
    /// Why it was rejected.
    pub reason: String,
}

/// Decides which files in a save folder are synced.
///
/// Patterns are matched against a file's path relative to its save folder,
/// with `/` separators:
///
/// - A pattern without `/` matches the file name at any depth: `*.bak`
///   excludes `a.bak` and `slot1/a.bak`.
/// - A pattern with `/` is matched from the save folder: `slot1/*.sav`.
/// - `*` and `?` never cross `/`; `**` does.
/// - Matching is case-sensitive on every OS.
///
/// A file is synced if `include` is empty or one include pattern matches,
/// and no exclude pattern matches. Exclude always wins.
#[derive(Debug, Clone)]
pub struct SaveFilter {
    include: Option<GlobSet>,
    exclude: GlobSet,
}

impl SaveFilter {
    /// Compiles include and exclude patterns.
    pub fn new(include: &[Glob], exclude: &[Glob]) -> Result<Self, PatternError> {
        let include = if include.is_empty() {
            None
        } else {
            Some(compile(include)?)
        };
        Ok(Self {
            include,
            exclude: compile(exclude)?,
        })
    }

    /// A filter that syncs every file.
    pub fn everything() -> Self {
        Self {
            include: None,
            exclude: GlobSet::empty(),
        }
    }

    /// Whether the file at `relative` (with `/` separators) is synced.
    pub fn matches(&self, relative: &str) -> bool {
        let included = self
            .include
            .as_ref()
            .is_none_or(|set| set.is_match(relative));
        included && !self.exclude.is_match(relative)
    }
}

fn compile(patterns: &[Glob]) -> Result<GlobSet, PatternError> {
    let mut set = GlobSetBuilder::new();
    for pattern in patterns {
        set.add(compile_one(pattern.as_str())?);
    }
    set.build().map_err(|e| PatternError {
        pattern: String::new(),
        reason: e.to_string(),
    })
}

fn compile_one(pattern: &str) -> Result<globset::Glob, PatternError> {
    let reject = |reason: &str| PatternError {
        pattern: pattern.to_owned(),
        reason: reason.to_owned(),
    };
    if pattern.is_empty() {
        return Err(reject("pattern is empty"));
    }
    if pattern.contains('\\') {
        return Err(reject("use `/` as the separator"));
    }
    if pattern.starts_with('/') {
        return Err(reject("patterns are relative to the save folder"));
    }
    if pattern.split('/').any(|part| part == "..") {
        return Err(reject("`..` is not allowed"));
    }
    let anchored = if pattern.contains('/') {
        pattern.to_owned()
    } else {
        format!("**/{pattern}")
    };
    GlobBuilder::new(&anchored)
        .literal_separator(true)
        .backslash_escape(false)
        .build()
        .map_err(|e| reject(&e.kind().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(include: &[&str], exclude: &[&str]) -> SaveFilter {
        let globs = |list: &[&str]| list.iter().map(|p| Glob::new(*p)).collect::<Vec<_>>();
        SaveFilter::new(&globs(include), &globs(exclude)).unwrap()
    }

    #[test]
    fn empty_filter_syncs_everything() {
        let f = filter(&[], &[]);
        assert!(f.matches("save.dat"));
        assert!(f.matches("deep/folder/file"));
        assert!(SaveFilter::everything().matches("x"));
    }

    #[test]
    fn name_patterns_match_at_any_depth() {
        let f = filter(&[], &["*.bak"]);
        assert!(!f.matches("a.bak"));
        assert!(!f.matches("slot1/a.bak"));
        assert!(f.matches("a.sav"));
    }

    #[test]
    fn path_patterns_are_anchored_and_star_does_not_cross_folders() {
        let f = filter(&["slot1/*.sav"], &[]);
        assert!(f.matches("slot1/a.sav"));
        assert!(!f.matches("slot1/deeper/a.sav"));
        assert!(!f.matches("other/slot1/a.sav"));
        let deep = filter(&["slot1/**/*.sav"], &[]);
        assert!(deep.matches("slot1/deeper/a.sav"));
    }

    #[test]
    fn exclude_wins_over_include() {
        let f = filter(&["*.sav"], &["autosave*"]);
        assert!(f.matches("slot1.sav"));
        assert!(!f.matches("autosave1.sav"));
        assert!(!f.matches("notes.txt"));
    }

    #[test]
    fn matching_is_case_sensitive() {
        let f = filter(&["*.sav"], &[]);
        assert!(!f.matches("SLOT.SAV"));
    }

    #[test]
    fn rejects_unsafe_or_broken_patterns() {
        for bad in ["", "/abs/*.sav", "..", "a/../b", "a\\b", "[unclosed"] {
            let result = SaveFilter::new(&[Glob::new(bad)], &[]);
            assert!(result.is_err(), "{bad:?} should be rejected");
        }
    }
}

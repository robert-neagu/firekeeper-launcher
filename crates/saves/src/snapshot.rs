//! Snapshots: scanning save files on disk into a file manifest, and diffing
//! two manifests.
//!
//! How a spec path becomes files:
//!
//! - The template is split into a **base** (the segments before the first one
//!   with a glob character) and an optional **pattern** (the rest).
//! - No pattern, base is a folder: every file under it. Each entry's `root`
//!   is the template and `path` is relative to it.
//! - No pattern, base is a file: that file. `root` is the template's parent
//!   folder and `path` is the file name.
//! - With a pattern: files and folders under the base that match it, one
//!   segment per folder level (`*` and `?` never cross `/`). A matching
//!   folder brings its whole subtree. `root` is the base template. A pattern
//!   containing `**` walks the base recursively.
//!
//! So `root` is always a folder template, and restore writes each file to
//! `resolve(root)/path`.
//!
//! Safety: symlinks inside save folders are skipped and reported, never
//! followed. A matched file that cannot be read, or whose name cannot be
//! stored safely, stops the scan with an error naming it, instead of
//! producing a snapshot that silently lacks it.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use firekeeper_core::{
    FileEntry, Hash, PathContext, PathTemplate, RelPath, RelPathError, SaveSpec, TemplateError,
    Timestamp,
};
use globset::{GlobBuilder, GlobMatcher};

use crate::filter::{PatternError, SaveFilter};

/// Specs larger than this (500 MiB) get a warning: they usually caught game
/// data instead of saves.
pub const LARGE_SPEC_BYTES: u64 = 500 * 1024 * 1024;

/// Options for [`scan`].
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Total size above which [`ScanReport::too_large`] is set.
    pub large_spec_bytes: u64,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            large_spec_bytes: LARGE_SPEC_BYTES,
        }
    }
}

/// Errors that stop a scan.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SnapshotError {
    /// The spec's include or exclude patterns are invalid.
    #[error(transparent)]
    Pattern(#[from] PatternError),
    /// A save file or folder could not be read.
    #[error("could not read {path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// A file's name is not valid UTF-8, so it cannot be synced. The user can
    /// rename it or add an exclude pattern.
    #[error("{0} has a name that is not valid UTF-8; rename it or exclude it")]
    NonUtf8Name(PathBuf),
    /// A file's name cannot be stored safely (for example it contains a
    /// backslash). The user can rename it or add an exclude pattern.
    #[error("{path} cannot be synced; rename it or exclude it: {source}")]
    UnsafeName {
        /// The file.
        path: PathBuf,
        /// Why its relative path was rejected.
        source: RelPathError,
    },
}

/// Why part of a spec produced no files. None of these stop a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The template's placeholder has no value on this device.
    NotApplicable,
    /// The template is malformed.
    InvalidTemplate(TemplateError),
    /// The template's pattern is not a valid glob.
    InvalidGlob(String),
    /// Nothing exists at the resolved path.
    Missing,
    /// A symlink inside a save folder. Symlinks are never followed.
    Symlink,
    /// A temporary file Firekeeper left behind (for example when a restore
    /// was killed). Never synced; the next restore removes it.
    FirekeeperTemp,
    /// A file a game store keeps for its own cloud sync, such as Steam's
    /// `steam_autocloud.vdf`. Not a save, so never synced or restored.
    StoreMetadata,
    /// A file in a save folder that the spec's include or exclude patterns
    /// leave out.
    Excluded,
}

/// Something the scan did not include, for the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The spec path it came from.
    pub template: PathTemplate,
    /// The real path, when there is one.
    pub path: Option<PathBuf>,
    /// Why it was skipped.
    pub reason: SkipReason,
}

/// The files of a spec at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Every file, sorted by root and path.
    pub files: Vec<FileEntry>,
    /// Total size of all files in bytes.
    pub total_size: u64,
}

impl Snapshot {
    /// The distinct blob hashes, for asking a backend which are missing.
    pub fn hashes(&self) -> Vec<Hash> {
        let mut seen = HashSet::new();
        self.files
            .iter()
            .map(|f| f.hash)
            .filter(|h| seen.insert(*h))
            .collect()
    }
}

/// The result of [`scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanReport {
    /// The files found.
    pub snapshot: Snapshot,
    /// What was skipped, and why.
    pub skipped: Vec<Skipped>,
    /// The paths of the files found, parallel to `snapshot.files`.
    pub disk_paths: Vec<PathBuf>,
    /// The resolved root folder of each file found (its `FileEntry.root` on
    /// this device), parallel to `snapshot.files`.
    pub root_dirs: Vec<PathBuf>,
    /// The snapshot is larger than the warning threshold.
    pub too_large: bool,
}

/// Scans every path of `spec` on this device and hashes the files.
pub fn scan(
    spec: &SaveSpec,
    ctx: &PathContext,
    options: &ScanOptions,
) -> Result<ScanReport, SnapshotError> {
    let filter = SaveFilter::new(&spec.include, &spec.exclude)?;
    let mut scanner = Scanner {
        filter: &filter,
        found: BTreeMap::new(),
        seen: HashSet::new(),
        skipped: Vec::new(),
    };
    for template in &spec.paths {
        scanner.scan_template(template, ctx)?;
    }
    // A file that one spec path leaves out may still come in through
    // another; then it is not skipped. Report each excluded file once.
    let seen = &scanner.seen;
    let mut excluded = HashSet::new();
    scanner.skipped.retain(|s| match (&s.reason, &s.path) {
        (SkipReason::Excluded, Some(path)) => !seen.contains(path) && excluded.insert(path.clone()),
        _ => true,
    });

    let mut files = Vec::with_capacity(scanner.found.len());
    let mut disk_paths = Vec::with_capacity(scanner.found.len());
    let mut root_dirs = Vec::with_capacity(scanner.found.len());
    let mut total_size = 0u64;
    for (_, (entry, disk, root_dir)) in scanner.found {
        total_size += entry.size;
        files.push(entry);
        disk_paths.push(disk);
        root_dirs.push(root_dir);
    }
    Ok(ScanReport {
        too_large: total_size > options.large_spec_bytes,
        snapshot: Snapshot { files, total_size },
        skipped: scanner.skipped,
        disk_paths,
        root_dirs,
    })
}

struct Scanner<'a> {
    filter: &'a SaveFilter,
    /// Keyed by (root, path) for a stable order.
    found: BTreeMap<(String, String), (FileEntry, PathBuf, PathBuf)>,
    /// Real paths already included, so overlapping spec paths do not add a
    /// file twice.
    seen: HashSet<PathBuf>,
    skipped: Vec<Skipped>,
}

impl Scanner<'_> {
    fn skip(&mut self, template: &PathTemplate, path: Option<PathBuf>, reason: SkipReason) {
        self.skipped.push(Skipped {
            template: template.clone(),
            path,
            reason,
        });
    }

    fn scan_template(
        &mut self,
        template: &PathTemplate,
        ctx: &PathContext,
    ) -> Result<(), SnapshotError> {
        let (base, pattern) = split_glob(template);
        let base_dir = match base.resolve(ctx) {
            Ok(path) => path,
            Err(TemplateError::NotAvailable(_)) => {
                self.skip(template, None, SkipReason::NotApplicable);
                return Ok(());
            }
            Err(err) => {
                self.skip(template, None, SkipReason::InvalidTemplate(err));
                return Ok(());
            }
        };
        // The base itself may be a symlink (for example a Wine Documents
        // link); following it is fine, it is what the template names.
        let meta = match fs::metadata(&base_dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.skip(template, Some(base_dir), SkipReason::Missing);
                return Ok(());
            }
            Err(source) => {
                return Err(SnapshotError::Io {
                    path: base_dir,
                    source,
                });
            }
        };

        match pattern {
            None if meta.is_dir() => self.add_tree(template, &base, &base_dir, &base_dir),
            None => {
                let Some(parent) = parent_template(&base) else {
                    self.skip(
                        template,
                        Some(base_dir),
                        SkipReason::InvalidTemplate(TemplateError::Empty),
                    );
                    return Ok(());
                };
                let folder = base_dir.parent().unwrap_or(&base_dir).to_path_buf();
                self.add_file(&parent, &folder, &base_dir)
            }
            Some(_) if !meta.is_dir() => {
                self.skip(template, Some(base_dir), SkipReason::Missing);
                Ok(())
            }
            Some(pattern) => self.expand(template, &base, &base_dir, &pattern),
        }
    }

    /// Adds files under `base_dir` matching `pattern`.
    fn expand(
        &mut self,
        template: &PathTemplate,
        root: &PathTemplate,
        base_dir: &Path,
        pattern: &str,
    ) -> Result<(), SnapshotError> {
        if pattern.split('/').any(|s| s == "**") {
            let Some(matcher) = self.compile(template, pattern) else {
                return Ok(());
            };
            return self.expand_recursive(template, root, base_dir, base_dir, &matcher);
        }
        let mut segments = Vec::new();
        for segment in pattern.split('/') {
            let Some(matcher) = self.compile(template, segment) else {
                return Ok(());
            };
            segments.push(matcher);
        }
        self.expand_level(template, root, base_dir, base_dir, &segments)
    }

    fn compile(&mut self, template: &PathTemplate, pattern: &str) -> Option<GlobMatcher> {
        match GlobBuilder::new(pattern)
            .literal_separator(true)
            .backslash_escape(false)
            .build()
        {
            Ok(glob) => Some(glob.compile_matcher()),
            Err(err) => {
                self.skip(template, None, SkipReason::InvalidGlob(err.to_string()));
                None
            }
        }
    }

    /// Matches one pattern segment per folder level.
    fn expand_level(
        &mut self,
        template: &PathTemplate,
        root: &PathTemplate,
        base_dir: &Path,
        dir: &Path,
        segments: &[GlobMatcher],
    ) -> Result<(), SnapshotError> {
        let Some((segment, rest)) = segments.split_first() else {
            return Ok(());
        };
        for (path, name, kind) in read_dir_sorted(dir)? {
            if !segment.is_match(&name) {
                continue;
            }
            match kind {
                EntryKind::Symlink => self.skip(template, Some(path), SkipReason::Symlink),
                EntryKind::Dir if rest.is_empty() => {
                    self.add_tree(template, root, base_dir, &path)?;
                }
                EntryKind::Dir => self.expand_level(template, root, base_dir, &path, rest)?,
                EntryKind::File if rest.is_empty() => self.add_file(root, base_dir, &path)?,
                EntryKind::File => {}
            }
        }
        Ok(())
    }

    /// Walks everything under `dir`, matching the whole relative path (for
    /// patterns with `**`).
    fn expand_recursive(
        &mut self,
        template: &PathTemplate,
        root: &PathTemplate,
        base_dir: &Path,
        dir: &Path,
        matcher: &GlobMatcher,
    ) -> Result<(), SnapshotError> {
        for (path, _, kind) in read_dir_sorted(dir)? {
            let relative = relative_string(base_dir, &path)?;
            let matched = matcher.is_match(&relative);
            match kind {
                EntryKind::Symlink => {
                    if matched {
                        self.skip(template, Some(path), SkipReason::Symlink);
                    }
                }
                EntryKind::Dir if matched => self.add_tree(template, root, base_dir, &path)?,
                EntryKind::Dir => {
                    self.expand_recursive(template, root, base_dir, &path, matcher)?;
                }
                EntryKind::File if matched => self.add_file(root, base_dir, &path)?,
                EntryKind::File => {}
            }
        }
        Ok(())
    }

    /// Adds every file under `dir`.
    fn add_tree(
        &mut self,
        template: &PathTemplate,
        root: &PathTemplate,
        base_dir: &Path,
        dir: &Path,
    ) -> Result<(), SnapshotError> {
        for (path, _, kind) in read_dir_sorted(dir)? {
            match kind {
                EntryKind::Symlink => self.skip(template, Some(path), SkipReason::Symlink),
                EntryKind::Dir => self.add_tree(template, root, base_dir, &path)?,
                EntryKind::File => self.add_file(root, base_dir, &path)?,
            }
        }
        Ok(())
    }

    /// Hashes one file and records it, unless the filter excludes it or it
    /// is already recorded.
    fn add_file(
        &mut self,
        root: &PathTemplate,
        base_dir: &Path,
        path: &Path,
    ) -> Result<(), SnapshotError> {
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_firekeeper_temp)
        {
            self.skip(root, Some(path.to_path_buf()), SkipReason::FirekeeperTemp);
            return Ok(());
        }
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_store_metadata)
        {
            self.skip(root, Some(path.to_path_buf()), SkipReason::StoreMetadata);
            return Ok(());
        }
        if self.seen.contains(path) {
            return Ok(());
        }
        let relative = relative_string(base_dir, path)?;
        if !self.filter.matches(&relative) {
            self.skip(root, Some(path.to_path_buf()), SkipReason::Excluded);
            return Ok(());
        }
        let rel_path = RelPath::new(relative).map_err(|source| SnapshotError::UnsafeName {
            path: path.to_path_buf(),
            source,
        })?;
        let io = |source| SnapshotError::Io {
            path: path.to_path_buf(),
            source,
        };
        let meta = fs::metadata(path).map_err(io)?;
        let hash = hash_file(path).map_err(io)?;
        let mtime = meta
            .modified()
            .map(Timestamp::from)
            .unwrap_or_else(|_| Timestamp::from(std::time::UNIX_EPOCH));
        let entry = FileEntry {
            root: root.clone(),
            path: rel_path,
            size: meta.len(),
            hash,
            mtime,
        };
        self.seen.insert(path.to_path_buf());
        self.found.insert(
            (root.as_str().to_owned(), entry.path.as_str().to_owned()),
            (entry, path.to_path_buf(), base_dir.to_path_buf()),
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum EntryKind {
    File,
    Dir,
    Symlink,
}

/// Lists a folder sorted by name, without following symlinks.
fn read_dir_sorted(dir: &Path) -> Result<Vec<(PathBuf, String, EntryKind)>, SnapshotError> {
    let io = |source| SnapshotError::Io {
        path: dir.to_path_buf(),
        source,
    };
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| SnapshotError::Io {
            path: path.clone(),
            source,
        })?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| SnapshotError::NonUtf8Name(path.clone()))?;
        let kind = if file_type.is_symlink() {
            EntryKind::Symlink
        } else if file_type.is_dir() {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        entries.push((path, name, kind));
    }
    entries.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(entries)
}

/// `path` relative to `base`, with `/` separators.
pub(crate) fn relative_string(base: &Path, path: &Path) -> Result<String, SnapshotError> {
    let relative = path.strip_prefix(base).unwrap_or(path);
    let mut parts = Vec::new();
    for component in relative.components() {
        let part = component
            .as_os_str()
            .to_str()
            .ok_or_else(|| SnapshotError::NonUtf8Name(path.to_path_buf()))?;
        parts.push(part);
    }
    Ok(parts.join("/"))
}

pub(crate) fn hash_file(path: &Path) -> std::io::Result<Hash> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(File::open(path)?)?;
    Ok(Hash::from_bytes(*hasher.finalize().as_bytes()))
}

fn is_glob_segment(segment: &str) -> bool {
    segment.contains(['*', '?', '[', ']', '{', '}'])
}

/// Splits a template into its glob-free base and the pattern after it.
pub fn split_glob(template: &PathTemplate) -> (PathTemplate, Option<String>) {
    let text = template.as_str();
    let text = match text.strip_suffix('/') {
        Some(t) if !t.is_empty() => t,
        _ => text,
    };
    let segments: Vec<&str> = text.split('/').collect();
    match segments.iter().position(|s| is_glob_segment(s)) {
        None => (PathTemplate::new(text), None),
        Some(first_glob) => {
            let base = segments[..first_glob].join("/");
            let base = if base.is_empty() {
                "/".to_owned()
            } else {
                base
            };
            (
                PathTemplate::new(base),
                Some(segments[first_glob..].join("/")),
            )
        }
    }
}

/// The template of a template's parent folder, if it has one.
fn parent_template(template: &PathTemplate) -> Option<PathTemplate> {
    let (parent, _) = template.as_str().rsplit_once('/')?;
    Some(PathTemplate::new(if parent.is_empty() {
        "/"
    } else {
        parent
    }))
}

/// Whether `name` is a temporary file Firekeeper creates next to save files
/// (`.firekeeper-*.tmp`). Scans skip these and restores clean them up.
pub fn is_firekeeper_temp(name: &str) -> bool {
    name.starts_with(".firekeeper-") && name.ends_with(".tmp")
}

/// Whether `name` is a file a game store keeps next to save files for its
/// own cloud sync (Steam's `steam_autocloud.vdf`, any case). It is not a
/// save: scans skip it and a restore never writes it.
pub fn is_store_metadata(name: &str) -> bool {
    STORE_METADATA
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
}

/// File names of store bookkeeping files, see [`is_store_metadata`].
const STORE_METADATA: &[&str] = &["steam_autocloud.vdf"];

/// Whether scanning `spec` on this device could include the file at
/// `target`: it lies under one of the spec's paths, matches that path's
/// pattern, and passes the include and exclude filter.
///
/// Restore uses this so a version can never write outside the game's save
/// locations.
pub fn covers(spec: &SaveSpec, filter: &SaveFilter, ctx: &PathContext, target: &Path) -> bool {
    let skipped_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| is_firekeeper_temp(n) || is_store_metadata(n));
    !skipped_name
        && spec
            .paths
            .iter()
            .any(|template| covered_by(template, filter, ctx, target))
}

fn covered_by(
    template: &PathTemplate,
    filter: &SaveFilter,
    ctx: &PathContext,
    target: &Path,
) -> bool {
    let (base, pattern) = split_glob(template);
    let Ok(base_dir) = base.resolve(ctx) else {
        return false;
    };
    let Ok(rest) = target.strip_prefix(&base_dir) else {
        return false;
    };
    let Some(parts) = rest
        .components()
        .map(|c| c.as_os_str().to_str())
        .collect::<Option<Vec<&str>>>()
    else {
        return false;
    };
    match pattern {
        // A single file: the spec path itself, filtered by its name.
        None if parts.is_empty() => target
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| filter.matches(name)),
        // A folder: anything under it.
        None => filter.matches(&parts.join("/")),
        Some(pattern) => {
            if parts.is_empty() || !filter.matches(&parts.join("/")) {
                return false;
            }
            pattern_covers(&pattern, &parts)
        }
    }
}

/// Whether `parts` (a path relative to the pattern's base) or one of its
/// ancestors matches `pattern`, using the same rules as [`scan`].
fn pattern_covers(pattern: &str, parts: &[&str]) -> bool {
    let build = |p: &str| {
        GlobBuilder::new(p)
            .literal_separator(true)
            .backslash_escape(false)
            .build()
            .ok()
            .map(|g| g.compile_matcher())
    };
    if pattern.split('/').any(|s| s == "**") {
        let Some(matcher) = build(pattern) else {
            return false;
        };
        return (1..=parts.len()).any(|k| matcher.is_match(parts[..k].join("/")));
    }
    let segments: Vec<&str> = pattern.split('/').collect();
    if parts.len() < segments.len() {
        return false;
    }
    segments
        .iter()
        .zip(parts)
        .all(|(segment, part)| build(segment).is_some_and(|m| m.is_match(part)))
}

/// How two snapshots differ, file by file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    /// Files only in the current snapshot.
    pub added: Vec<FileEntry>,
    /// Files in both whose contents differ: (previous, current).
    pub changed: Vec<(FileEntry, FileEntry)>,
    /// Files only in the previous snapshot.
    pub removed: Vec<FileEntry>,
    /// Files in both with the same contents (a new mtime alone is not a
    /// change).
    pub unchanged: Vec<FileEntry>,
}

impl SnapshotDiff {
    /// Whether nothing was added, changed or removed.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

/// Compares two file manifests by (root, path) and content hash.
pub fn diff(previous: &[FileEntry], current: &[FileEntry]) -> SnapshotDiff {
    let key = |f: &FileEntry| (f.root.as_str().to_owned(), f.path.as_str().to_owned());
    let mut before: BTreeMap<_, &FileEntry> = previous.iter().map(|f| (key(f), f)).collect();
    let mut out = SnapshotDiff::default();
    for file in current {
        match before.remove(&key(file)) {
            None => out.added.push(file.clone()),
            Some(old) if old.hash == file.hash => out.unchanged.push(file.clone()),
            Some(old) => out.changed.push((old.clone(), file.clone())),
        }
    }
    out.removed = before.into_values().cloned().collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_glob_finds_the_first_glob_segment() {
        let split = |t: &str| {
            let (base, pattern) = split_glob(&PathTemplate::new(t));
            (base.as_str().to_owned(), pattern)
        };
        assert_eq!(split("<home>/saves"), ("<home>/saves".into(), None));
        assert_eq!(split("<home>/saves/"), ("<home>/saves".into(), None));
        assert_eq!(
            split("<root>/Saves/*.sav"),
            ("<root>/Saves".into(), Some("*.sav".into()))
        );
        assert_eq!(
            split("<winAppData>/Studio/*/slot.dat"),
            ("<winAppData>/Studio".into(), Some("*/slot.dat".into()))
        );
        assert_eq!(
            split("<home>/Saves [[]old[]]/x"),
            ("<home>".into(), Some("Saves [[]old[]]/x".into()))
        );
        assert_eq!(split("/*.sav"), ("/".into(), Some("*.sav".into())));
    }

    #[test]
    fn parent_template_drops_the_last_segment() {
        let parent =
            |t: &str| parent_template(&PathTemplate::new(t)).map(|p| p.as_str().to_owned());
        assert_eq!(parent("<home>/a/b.sav"), Some("<home>/a".into()));
        assert_eq!(parent("/b.sav"), Some("/".into()));
        assert_eq!(parent("<home>"), None);
    }
}

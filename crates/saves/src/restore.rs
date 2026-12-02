//! Restoring a save version onto this device, and undoing a restore.
//!
//! A restore runs in two parts:
//!
//! 1. [`plan_restore`] works out every target path and checks it, without
//!    writing anything. This is also the dry run. It refuses (with
//!    [`RestoreError::NeedsUser`]) if any file would land outside the game's
//!    current save spec, pass through a symlink, break Windows naming rules
//!    (when they apply), or come from a path that does not exist on this
//!    device.
//! 2. [`restore`] carries the plan out:
//!    - **stage**: every blob is downloaded next to its target as a hidden
//!      temporary file and its hash checked. A failure here changes nothing.
//!    - **recover**: every file about to be overwritten or removed is copied
//!      into a new recovery folder, with a `recovery.json` describing it.
//!    - **apply**: staged files are renamed into place and extra files are
//!      removed. If anything fails here, everything already applied is put
//!      back from the recovery folder.
//!
//! [`undo_restore`] puts a recovery folder back, going through the same
//! stage, recover and apply steps, so an undo can itself be undone.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use firekeeper_core::{
    FileEntry, GameId, Hash, PathContext, PathTemplate, SaveSpec, SaveVersion, StorageBackend,
    TemplateError, Timestamp, VersionId,
};
use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::filter::SaveFilter;
use crate::snapshot::{
    ScanOptions, SkipReason, SnapshotError, covers, hash_file, is_firekeeper_temp,
    is_store_metadata, scan,
};

const RECOVERY_FILE: &str = "recovery.json";
const CHUNK: usize = 64 * 1024;

/// Options for [`plan_restore`].
#[derive(Debug, Clone)]
pub struct RestoreOptions {
    /// Remove local files the spec covers but the version does not contain
    /// (after copying them to the recovery folder). Without this, the next
    /// sync sees them as unsynced local changes. Default: on.
    pub remove_extra_files: bool,
    /// Apply Windows naming rules: reserved names, trailing dots and spaces,
    /// forbidden characters, and names that differ only by case. Default: on
    /// when running on Windows; the caller should also turn it on for games
    /// in a Proton or Wine prefix.
    pub windows_names: bool,
}

impl Default for RestoreOptions {
    fn default() -> Self {
        Self {
            remove_extra_files: true,
            windows_names: cfg!(windows),
        }
    }
}

/// Something that stops a restore until the user decides.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// A file's root uses a placeholder this device does not have.
    NotApplicable {
        /// The root template.
        root: PathTemplate,
    },
    /// A file's root template is malformed.
    InvalidRoot {
        /// The root template.
        root: PathTemplate,
        /// Why.
        reason: TemplateError,
    },
    /// A file would land outside the game's save spec.
    OutsideSaveSpec {
        /// Where it would land.
        target: PathBuf,
    },
    /// A file would be written through a symlink.
    Symlink {
        /// The symlink.
        path: PathBuf,
    },
    /// A recovery entry's target is not inside the folder it was recorded
    /// with (the recovery folder was edited).
    OutsideRecordedRoot {
        /// The target.
        target: PathBuf,
    },
    /// A folder exists where a file would be written.
    NotAFile {
        /// The folder.
        target: PathBuf,
    },
    /// A name is not allowed on Windows.
    WindowsName {
        /// The file.
        target: PathBuf,
        /// Which rule it breaks.
        reason: &'static str,
    },
    /// Two files differ only by case, which Windows treats as one file.
    CaseCollision {
        /// The first file.
        first: PathBuf,
        /// The second file.
        second: PathBuf,
    },
}

/// Errors from planning, restoring or undoing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RestoreError {
    /// The restore cannot go ahead safely; nothing was written.
    #[error("the restore needs a decision: {} problem(s)", .0.len())]
    NeedsUser(Vec<Problem>),
    /// Scanning the current files failed; nothing was written.
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    /// The storage backend failed; nothing was written.
    #[error(transparent)]
    Storage(#[from] firekeeper_core::Error),
    /// A file or folder could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// A downloaded blob did not match the version's manifest; nothing was
    /// written.
    #[error("downloaded data for {target} is corrupt: {reason}")]
    Corrupt {
        /// The file it was for.
        target: PathBuf,
        /// What did not match.
        reason: String,
    },
    /// Applying failed partway, and every change was put back.
    #[error("the restore failed and was rolled back: {0}")]
    RolledBack(Box<RestoreError>),
    /// Applying failed partway and putting things back also failed. The
    /// original files are still in the recovery folder.
    #[error("the restore failed ({cause}) and so did the rollback ({rollback}); original files are in {}", recovery.display())]
    RollbackFailed {
        /// Why the restore failed.
        cause: Box<RestoreError>,
        /// Why the rollback failed.
        rollback: Box<RestoreError>,
        /// The recovery folder holding the original files.
        recovery: PathBuf,
    },
    /// The recovery folder is not inside the recovery root.
    #[error("{} is not inside the recovery folder {}", path.display(), root.display())]
    OutsideRecoveryRoot {
        /// The recovery folder given.
        path: PathBuf,
        /// The recovery root.
        root: PathBuf,
    },
    /// A recovery folder is missing or unreadable.
    #[error("invalid recovery folder {}: {reason}", path.display())]
    BadRecovery {
        /// The folder.
        path: PathBuf,
        /// Why.
        reason: String,
    },
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> RestoreError + '_ {
    move |source| RestoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// What a restore will do to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    /// The file does not exist yet.
    Create,
    /// The file exists with different contents.
    Overwrite,
    /// The file already has the version's contents.
    Unchanged,
}

/// One file of a restore plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    /// The file in the version.
    pub entry: FileEntry,
    /// Where it goes on this device.
    pub target: PathBuf,
    /// The resolved root folder it goes under (its `entry.root` here).
    pub root: PathBuf,
    /// What will happen.
    pub action: FileAction,
}

/// Everything a restore will do, checked and ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    /// The game.
    pub game: GameId,
    /// The version being restored.
    pub version: VersionId,
    /// Every file in the version.
    pub files: Vec<PlannedFile>,
    /// Local files the version does not contain, to be removed.
    pub removals: Vec<PathBuf>,
    /// The root folder of each removal, parallel to `removals`.
    removal_roots: Vec<PathBuf>,
    /// Temporary files left by an interrupted restore or undo, to be deleted
    /// first. They are Firekeeper's own copies, so they are not kept.
    pub leftovers: Vec<PathBuf>,
}

impl RestorePlan {
    /// Whether running the plan would change nothing.
    pub fn is_noop(&self) -> bool {
        self.removals.is_empty()
            && self.leftovers.is_empty()
            && self.files.iter().all(|f| f.action == FileAction::Unchanged)
    }
}

/// Works out and checks a restore without writing anything.
///
/// `spec` is the game's current save spec on this device: every file must
/// land somewhere it covers.
pub fn plan_restore(
    version: &SaveVersion,
    spec: &SaveSpec,
    ctx: &PathContext,
    options: &RestoreOptions,
) -> Result<RestorePlan, RestoreError> {
    let filter = SaveFilter::new(&spec.include, &spec.exclude).map_err(SnapshotError::from)?;
    let key = |p: &Path| path_key(p, options.windows_names);
    let mut problems = Vec::new();
    let mut files = Vec::new();
    let mut seen: HashMap<String, PathBuf> = HashMap::new();

    for entry in &version.manifest {
        // Older versions may hold a store's bookkeeping file (backed up
        // before scans skipped it). It is not a save: leave the local one
        // alone rather than refuse the whole restore.
        let name = entry.path.as_str().rsplit('/').next().unwrap_or_default();
        if is_store_metadata(name) {
            continue;
        }
        let root_dir = match entry.root.resolve(ctx) {
            Ok(dir) => dir,
            Err(TemplateError::NotAvailable(_)) => {
                problems.push(Problem::NotApplicable {
                    root: entry.root.clone(),
                });
                continue;
            }
            Err(reason) => {
                problems.push(Problem::InvalidRoot {
                    root: entry.root.clone(),
                    reason,
                });
                continue;
            }
        };
        let target = entry.path.to_path_under(&root_dir);
        if !covers(spec, &filter, ctx, &target) {
            problems.push(Problem::OutsideSaveSpec { target });
            continue;
        }
        if let Some(link) = symlink_between(&root_dir, &target) {
            problems.push(Problem::Symlink { path: link });
            continue;
        }
        if options.windows_names {
            if let Some(reason) = entry.path.components().find_map(windows_name_problem) {
                problems.push(Problem::WindowsName {
                    target: target.clone(),
                    reason,
                });
            }
        }
        if let Some(first) = seen.insert(key(&target), target.clone()) {
            problems.push(Problem::CaseCollision {
                first,
                second: target.clone(),
            });
        }
        let action = match std::fs::symlink_metadata(&target) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => FileAction::Create,
            Err(source) => {
                return Err(RestoreError::Io {
                    path: target,
                    source,
                });
            }
            Ok(meta) if meta.is_dir() => {
                problems.push(Problem::NotAFile { target });
                continue;
            }
            Ok(meta) if meta.len() != entry.size => FileAction::Overwrite,
            Ok(_) => {
                let local = hash_file(&target).map_err(io_err(&target))?;
                if local == entry.hash {
                    FileAction::Unchanged
                } else {
                    FileAction::Overwrite
                }
            }
        };
        files.push(PlannedFile {
            entry: entry.clone(),
            target,
            root: root_dir,
            action,
        });
    }

    if !problems.is_empty() {
        return Err(RestoreError::NeedsUser(problems));
    }

    let current = scan(spec, ctx, &ScanOptions::default())?;
    let leftovers = current
        .skipped
        .iter()
        .filter(|s| s.reason == SkipReason::FirekeeperTemp)
        .filter_map(|s| s.path.clone())
        .collect();
    let mut removals = Vec::new();
    let mut removal_roots = Vec::new();
    if options.remove_extra_files {
        let wanted: HashSet<String> = files.iter().map(|f| key(&f.target)).collect();
        for (path, root) in current.disk_paths.into_iter().zip(current.root_dirs) {
            if !wanted.contains(&key(&path)) {
                removals.push(path);
                removal_roots.push(root);
            }
        }
    }

    Ok(RestorePlan {
        game: version.game,
        version: version.id,
        files,
        removals,
        removal_roots,
        leftovers,
    })
}

/// A comparison key for paths; case-insensitive under Windows rules.
fn path_key(path: &Path, windows: bool) -> String {
    let text = path.to_string_lossy();
    if windows {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// The first symlink strictly below `root` on the way to `target`, if any.
fn symlink_between(root: &Path, target: &Path) -> Option<PathBuf> {
    target
        .ancestors()
        .take_while(|a| *a != root && a.starts_with(root))
        .find(|a| {
            std::fs::symlink_metadata(a)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
        })
        .map(Path::to_path_buf)
}

/// Why `name` is not allowed as a file or folder name on Windows.
pub fn windows_name_problem(name: &str) -> Option<&'static str> {
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("names may not end with a dot or a space");
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c < ' ')
    {
        return Some("names may not contain < > : \" | ? * or control characters");
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        return Some("this name is reserved by Windows");
    }
    None
}

/// Where a staged file's contents come from.
#[derive(Debug, Clone)]
enum Source {
    Blob { hash: Hash, size: u64 },
    File(PathBuf),
}

/// One change to make: write `source` to `target`, or remove `target`.
#[derive(Debug, Clone)]
struct Op {
    target: PathBuf,
    /// The save folder `target` belongs to; recorded for undo's checks.
    root: PathBuf,
    source: Option<Source>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RecoveryManifest {
    game: GameId,
    created_at: Timestamp,
    reason: String,
    /// The version a restore wrote; absent for undos and older folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<VersionId>,
    entries: Vec<RecoveryEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RecoveryEntry {
    /// The file that was changed.
    target: PathBuf,
    /// The save folder it belongs to. Undo only writes inside it.
    root: PathBuf,
    /// Its previous contents, as a file name in `files/`; `None` if it did
    /// not exist.
    backup: Option<String>,
}

/// What a restore or undo did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    /// The recovery folder holding everything the restore replaced. Pass it
    /// to [`undo_restore`] to go back. `None` if nothing changed.
    pub recovery: Option<PathBuf>,
    /// Files written.
    pub written: usize,
    /// Files removed.
    pub removed: usize,
    /// Leftover temporary files deleted.
    pub leftovers_removed: usize,
}

/// Carries out a plan from [`plan_restore`].
///
/// `recovery_root` is the folder that holds recovery folders; a new one is
/// made inside it for this restore.
pub async fn restore(
    plan: &RestorePlan,
    storage: &dyn StorageBackend,
    recovery_root: &Path,
) -> Result<RestoreReport, RestoreError> {
    let mut ops: Vec<Op> = plan
        .files
        .iter()
        .filter(|f| f.action != FileAction::Unchanged)
        .map(|f| Op {
            target: f.target.clone(),
            root: f.root.clone(),
            source: Some(Source::Blob {
                hash: f.entry.hash,
                size: f.entry.size,
            }),
        })
        .collect();
    ops.extend(
        plan.removals
            .iter()
            .zip(&plan.removal_roots)
            .map(|(target, root)| Op {
                target: target.clone(),
                root: root.clone(),
                source: None,
            }),
    );
    let mut leftovers_removed = 0;
    for leftover in &plan.leftovers {
        let is_temp = leftover
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_firekeeper_temp);
        if !is_temp {
            continue;
        }
        match fs::remove_file(leftover).await {
            Ok(()) => leftovers_removed += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(io_err(leftover)(err)),
        }
    }
    let reason = format!("restore of version {}", plan.version);
    let mut report = run(
        plan.game,
        &reason,
        Some(plan.version),
        &ops,
        Some(storage),
        recovery_root,
    )
    .await?;
    report.leftovers_removed = leftovers_removed;
    Ok(report)
}

/// What a recovery folder holds, for showing an undo before running it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryInfo {
    /// The game it belongs to.
    pub game: GameId,
    /// When it was made.
    pub created_at: Timestamp,
    /// Why it was made, such as `restore of version …`.
    pub reason: String,
    /// The version the restore wrote, when it was a restore (recovery
    /// folders made before this field existed have none).
    pub version: Option<VersionId>,
    /// Files an undo would put back (they existed before).
    pub restores: Vec<PathBuf>,
    /// Files an undo would remove (they did not exist before).
    pub removes: Vec<PathBuf>,
}

/// Reads a recovery folder without changing anything.
pub async fn read_recovery(recovery_dir: &Path) -> Result<RecoveryInfo, RestoreError> {
    let manifest = load_recovery(recovery_dir).await?;
    let (restores, removes): (Vec<_>, Vec<_>) =
        manifest.entries.iter().partition(|e| e.backup.is_some());
    Ok(RecoveryInfo {
        game: manifest.game,
        created_at: manifest.created_at,
        reason: manifest.reason.clone(),
        version: manifest.version,
        restores: restores.into_iter().map(|e| e.target.clone()).collect(),
        removes: removes.into_iter().map(|e| e.target.clone()).collect(),
    })
}

async fn load_recovery(recovery_dir: &Path) -> Result<RecoveryManifest, RestoreError> {
    let bad = |reason: String| RestoreError::BadRecovery {
        path: recovery_dir.to_path_buf(),
        reason,
    };
    let bytes = fs::read(recovery_dir.join(RECOVERY_FILE))
        .await
        .map_err(|e| bad(e.to_string()))?;
    serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))
}

/// Checks for [`undo_restore`].
#[derive(Debug, Clone, Copy, Default)]
pub struct UndoOptions<'a> {
    /// The game's current save spec and placeholder values. When given,
    /// every file the undo would write or remove must be covered by it.
    pub spec: Option<(&'a SaveSpec, &'a PathContext)>,
    /// Allow a recovery folder outside the recovery root.
    pub allow_outside_root: bool,
    /// Allow targets the current save spec does not cover (for example after
    /// the spec changed since the restore).
    pub allow_uncovered: bool,
}

/// Puts back the files saved in `recovery_dir` by an earlier restore.
///
/// Refuses, writing nothing, if `recovery_dir` is not inside
/// `recovery_root`, if an entry's target is not inside the save folder it
/// was recorded with, if a symlink lies between that folder and the target,
/// or (with [`UndoOptions::spec`]) if the current save spec does not cover a
/// target. The first and last can be overridden in `options`.
///
/// The current files are first saved into a new recovery folder under
/// `recovery_root`, so the undo can be undone too.
pub async fn undo_restore(
    recovery_dir: &Path,
    recovery_root: &Path,
    options: &UndoOptions<'_>,
) -> Result<RestoreReport, RestoreError> {
    let bad = |reason: String| RestoreError::BadRecovery {
        path: recovery_dir.to_path_buf(),
        reason,
    };
    if !options.allow_outside_root && !is_inside(recovery_dir, recovery_root) {
        return Err(RestoreError::OutsideRecoveryRoot {
            path: recovery_dir.to_path_buf(),
            root: recovery_root.to_path_buf(),
        });
    }
    let manifest = load_recovery(recovery_dir).await?;
    let filter = match options.spec {
        Some((spec, _)) => {
            Some(SaveFilter::new(&spec.include, &spec.exclude).map_err(SnapshotError::from)?)
        }
        None => None,
    };
    let mut problems = Vec::new();
    let mut ops = Vec::new();
    for entry in manifest.entries {
        if !entry.target.is_absolute() || !entry.root.is_absolute() {
            return Err(bad(format!("{} is not absolute", entry.target.display())));
        }
        // `Path::starts_with` compares components without resolving `..`,
        // so `<root>/../elsewhere` would pass the check below.
        for path in [&entry.target, &entry.root] {
            if has_dot_components(path) {
                return Err(bad(format!(
                    "{} contains `.` or `..` components",
                    path.display()
                )));
            }
        }
        if entry.target == entry.root || !entry.target.starts_with(&entry.root) {
            problems.push(Problem::OutsideRecordedRoot {
                target: entry.target,
            });
            continue;
        }
        if let Some(link) = symlink_between(&entry.root, &entry.target) {
            problems.push(Problem::Symlink { path: link });
            continue;
        }
        if let (Some((spec, ctx)), Some(filter)) = (options.spec, &filter) {
            if !options.allow_uncovered && !covers(spec, filter, ctx, &entry.target) {
                problems.push(Problem::OutsideSaveSpec {
                    target: entry.target,
                });
                continue;
            }
        }
        let source = match entry.backup {
            Some(name) if is_plain_file_name(&name) => {
                Some(Source::File(recovery_dir.join("files").join(name)))
            }
            Some(name) => return Err(bad(format!("bad backup name {name:?}"))),
            None => None,
        };
        ops.push(Op {
            target: entry.target,
            root: entry.root,
            source,
        });
    }
    if !problems.is_empty() {
        return Err(RestoreError::NeedsUser(problems));
    }
    let reason = format!("undo of {}", recovery_dir.display());
    run(manifest.game, &reason, None, &ops, None, recovery_root).await
}

/// Whether `path` has `.` or `..` components. `Path::components` drops a
/// `.` in the middle of a path, so the text is checked too (splitting on
/// both separators, which also catches Windows-style input on Linux).
fn has_dot_components(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
        || path
            .to_string_lossy()
            .split(['/', '\\'])
            .any(|segment| segment == "." || segment == "..")
}

/// Whether `path` is inside `root`, comparing real paths (symlinks
/// resolved). False if either cannot be resolved.
fn is_inside(path: &Path, root: &Path) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(root)) {
        (Ok(path), Ok(root)) => path != root && path.starts_with(root),
        _ => false,
    }
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_digit())
}

/// Stage, recover, apply, and roll back on failure.
async fn run(
    game: GameId,
    reason: &str,
    version: Option<VersionId>,
    ops: &[Op],
    storage: Option<&dyn StorageBackend>,
    recovery_root: &Path,
) -> Result<RestoreReport, RestoreError> {
    if ops.is_empty() {
        return Ok(RestoreReport {
            recovery: None,
            written: 0,
            removed: 0,
            leftovers_removed: 0,
        });
    }

    // 1. Stage. Nothing has changed yet if this fails.
    let mut staging = Staging::default();
    let staged = match staging.stage_all(ops, storage).await {
        Ok(staged) => staged,
        Err(err) => {
            staging.clean_up().await;
            return Err(err);
        }
    };

    // 2. Save what is about to change. Still nothing has changed if this
    // fails.
    let recovery = match save_recovery(game, reason, version, ops, recovery_root).await {
        Ok(recovery) => recovery,
        Err(err) => {
            staging.clean_up().await;
            return Err(err);
        }
    };

    // 3. Apply, rolling back on failure.
    let mut applied = 0;
    let mut outcome = Ok(());
    for (op, temp) in ops.iter().zip(&staged) {
        let step = match temp {
            Some(temp) => fs::rename(temp, &op.target)
                .await
                .map_err(io_err(&op.target)),
            None => match fs::remove_file(&op.target).await {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    Err(io_err(&op.target)(err))
                }
                _ => Ok(()),
            },
        };
        if let Err(err) = step {
            outcome = Err(err);
            break;
        }
        applied += 1;
    }

    if let Err(cause) = outcome {
        let rollback = roll_back(&ops[..applied], &recovery.dir, &recovery.backups).await;
        staging.clean_up().await;
        return Err(match rollback {
            Ok(()) => RestoreError::RolledBack(Box::new(cause)),
            Err(rollback) => RestoreError::RollbackFailed {
                cause: Box::new(cause),
                rollback: Box::new(rollback),
                recovery: recovery.dir,
            },
        });
    }
    // Staged files were renamed away; only created folders remain tracked,
    // and they are now in use.
    staging.temps.clear();

    Ok(RestoreReport {
        recovery: Some(recovery.dir),
        written: ops.iter().filter(|op| op.source.is_some()).count(),
        removed: ops.iter().filter(|op| op.source.is_none()).count(),
        leftovers_removed: 0,
    })
}

/// Temporary files and folders created while staging.
#[derive(Default)]
struct Staging {
    temps: Vec<PathBuf>,
    created_dirs: Vec<PathBuf>,
}

impl Staging {
    /// Stages every write; returns the temporary file for each op (`None`
    /// for removals).
    async fn stage_all(
        &mut self,
        ops: &[Op],
        storage: Option<&dyn StorageBackend>,
    ) -> Result<Vec<Option<PathBuf>>, RestoreError> {
        let mut out = Vec::with_capacity(ops.len());
        for (i, op) in ops.iter().enumerate() {
            let Some(source) = &op.source else {
                out.push(None);
                continue;
            };
            let parent = op.target.parent().ok_or_else(|| RestoreError::Io {
                path: op.target.clone(),
                source: std::io::Error::other("target has no parent folder"),
            })?;
            self.create_dirs(parent).await?;
            let temp = parent.join(format!(
                ".firekeeper-restore-{}-{i}.tmp",
                Timestamp::now().unix_nanos()
            ));
            self.temps.push(temp.clone());
            match source {
                Source::Blob { hash, size } => {
                    let storage = storage.ok_or_else(|| RestoreError::Corrupt {
                        target: op.target.clone(),
                        reason: "no storage to download from".into(),
                    })?;
                    download(storage, *hash, *size, &temp, &op.target).await?;
                }
                Source::File(path) => {
                    fs::copy(path, &temp).await.map_err(io_err(path))?;
                }
            }
            out.push(Some(temp));
        }
        Ok(out)
    }

    /// Creates `dir` and any missing parents, remembering which it made.
    async fn create_dirs(&mut self, dir: &Path) -> Result<(), RestoreError> {
        let mut missing = Vec::new();
        for ancestor in dir.ancestors() {
            if fs::try_exists(ancestor).await.map_err(io_err(ancestor))? {
                break;
            }
            missing.push(ancestor.to_path_buf());
        }
        for path in missing.into_iter().rev() {
            fs::create_dir(&path).await.map_err(io_err(&path))?;
            self.created_dirs.push(path);
        }
        Ok(())
    }

    /// Removes staged files and the folders made for them (if empty).
    async fn clean_up(&mut self) {
        for temp in self.temps.drain(..) {
            let _ = fs::remove_file(&temp).await;
        }
        for dir in self.created_dirs.drain(..).rev() {
            // Fails, harmlessly, if something else is in the folder.
            let _ = fs::remove_dir(&dir).await;
        }
    }
}

/// Downloads a blob into `temp`, checking its size and hash.
async fn download(
    storage: &dyn StorageBackend,
    hash: Hash,
    size: u64,
    temp: &Path,
    target: &Path,
) -> Result<(), RestoreError> {
    let mut blob = storage.get_blob(hash).await?;
    let mut file = fs::File::create(temp).await.map_err(io_err(temp))?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; CHUNK];
    let mut written = 0u64;
    loop {
        let n = blob.read(&mut buf).await.map_err(io_err(target))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).await.map_err(io_err(temp))?;
        written += n as u64;
    }
    file.sync_all().await.map_err(io_err(temp))?;
    let actual = Hash::from_bytes(*hasher.finalize().as_bytes());
    if actual != hash || written != size {
        return Err(RestoreError::Corrupt {
            target: target.to_path_buf(),
            reason: format!(
                "expected {size} bytes hashing to {hash}, got {written} bytes hashing to {actual}"
            ),
        });
    }
    Ok(())
}

struct Recovery {
    dir: PathBuf,
    /// For each op: the backup file of the target's previous contents, if it
    /// existed.
    backups: Vec<Option<PathBuf>>,
}

/// Copies every target that exists into a new recovery folder.
async fn save_recovery(
    game: GameId,
    reason: &str,
    version: Option<VersionId>,
    ops: &[Op],
    recovery_root: &Path,
) -> Result<Recovery, RestoreError> {
    let game_dir = recovery_root.join(game.to_string());
    let mut stamp = Timestamp::now().unix_nanos();
    let dir = loop {
        let candidate = game_dir.join(stamp.to_string());
        if !fs::try_exists(&candidate)
            .await
            .map_err(io_err(&candidate))?
        {
            break candidate;
        }
        stamp += 1;
    };
    let files_dir = dir.join("files");
    let result = async {
        fs::create_dir_all(&files_dir)
            .await
            .map_err(io_err(&files_dir))?;
        let mut entries = Vec::with_capacity(ops.len());
        let mut backups = Vec::with_capacity(ops.len());
        for (i, op) in ops.iter().enumerate() {
            let exists = fs::try_exists(&op.target)
                .await
                .map_err(io_err(&op.target))?;
            if exists {
                let name = i.to_string();
                let backup = files_dir.join(&name);
                fs::copy(&op.target, &backup)
                    .await
                    .map_err(io_err(&op.target))?;
                entries.push(RecoveryEntry {
                    target: op.target.clone(),
                    root: op.root.clone(),
                    backup: Some(name),
                });
                backups.push(Some(backup));
            } else {
                entries.push(RecoveryEntry {
                    target: op.target.clone(),
                    root: op.root.clone(),
                    backup: None,
                });
                backups.push(None);
            }
        }
        let manifest = RecoveryManifest {
            game,
            created_at: Timestamp::now(),
            reason: reason.to_owned(),
            version,
            entries,
        };
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| RestoreError::Io {
            path: dir.join(RECOVERY_FILE),
            source: std::io::Error::other(e),
        })?;
        let manifest_path = dir.join(RECOVERY_FILE);
        fs::write(&manifest_path, json)
            .await
            .map_err(io_err(&manifest_path))?;
        Ok(backups)
    }
    .await;
    match result {
        Ok(backups) => Ok(Recovery { dir, backups }),
        Err(err) => {
            let _ = fs::remove_dir_all(&dir).await;
            Err(err)
        }
    }
}

/// Puts back the targets of `applied` ops from their backups.
async fn roll_back(
    applied: &[Op],
    recovery_dir: &Path,
    backups: &[Option<PathBuf>],
) -> Result<(), RestoreError> {
    let mut first_error = None;
    for (i, op) in applied.iter().enumerate().rev() {
        let result = match backups.get(i).cloned().flatten() {
            Some(backup) => {
                let temp = op.target.with_file_name(format!(
                    ".firekeeper-rollback-{}-{i}.tmp",
                    Timestamp::now().unix_nanos()
                ));
                match fs::copy(&backup, &temp).await {
                    Ok(_) => fs::rename(&temp, &op.target).await,
                    Err(err) => Err(err),
                }
            }
            None => match fs::remove_file(&op.target).await {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        };
        if let Err(source) = result {
            first_error.get_or_insert(RestoreError::Io {
                path: op.target.clone(),
                source,
            });
        }
    }
    match first_error {
        None => Ok(()),
        Some(err) => {
            tracing::error!(recovery = %recovery_dir.display(), %err, "rollback failed");
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_name_rules() {
        for bad in [
            "CON", "con.txt", "Nul", "COM1", "lpt9.sav", "a.", "a ", "a:b", "a?b", "a\u{1}",
        ] {
            assert!(
                windows_name_problem(bad).is_some(),
                "{bad:?} should be refused"
            );
        }
        for ok in [
            "CONSOLE", "COM0", "COM10", "save.dat", "a b", ".hidden", "über",
        ] {
            assert!(
                windows_name_problem(ok).is_none(),
                "{ok:?} should be allowed"
            );
        }
    }

    #[test]
    fn dot_components_are_detected() {
        let base = Path::new("saves");
        assert!(has_dot_components(&base.join("..").join("x")));
        assert!(has_dot_components(&base.join(".").join("x")));
        assert!(has_dot_components(Path::new("saves/./x")));
        assert!(has_dot_components(Path::new("saves\\..\\x")));
        assert!(!has_dot_components(&base.join(".hidden").join("x..y")));
    }

    #[test]
    fn recovery_backup_names_are_plain() {
        assert!(is_plain_file_name("12"));
        assert!(!is_plain_file_name("../12"));
        assert!(!is_plain_file_name(""));
    }
}

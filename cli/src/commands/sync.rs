//! `firekeeper backup`, `restore`, `undo`, `history`, `pin` and `unpin`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use firekeeper_core::{
    CommitOutcome, FileEntry, Hash, SaveVersion, StorageBackend, Timestamp, VersionId,
};
use firekeeper_saves::restore::{
    FileAction, Problem, RestoreError, RestoreOptions, plan_restore, read_recovery, undo_restore,
};
use firekeeper_saves::snapshot::{ScanOptions, diff, scan};

use crate::app::{App, find_version, human_size, path_context, short_version, windows_names};

/// The files of the version this device last synced (empty if none, or if
/// it was deleted).
async fn last_synced_files(
    storage: &dyn StorageBackend,
    game: firekeeper_core::GameId,
    last: Option<VersionId>,
) -> Result<Vec<FileEntry>> {
    let Some(last) = last else {
        return Ok(Vec::new());
    };
    let versions = storage.list_versions(game).await?;
    Ok(versions
        .into_iter()
        .find(|v| v.id == last)
        .map(|v| v.manifest)
        .unwrap_or_default())
}

/// `backup`.
pub async fn backup(app: &mut App, query: &str, dry_run: bool) -> Result<()> {
    let game = app.library.find(query)?;
    let Some(spec) = &game.game.save_spec else {
        bail!(
            "{:?} has no save locations; run `firekeeper saves detect` or `saves set` first",
            game.game.title
        );
    };
    let ctx = path_context(game)?;
    let report = scan(spec, &ctx, &ScanOptions::default())?;
    if report.too_large {
        eprintln!(
            "warning: {} of save files; the save locations may include game data",
            human_size(report.snapshot.total_size)
        );
    }
    if report.snapshot.files.is_empty() {
        bail!("no save files found; check `firekeeper saves preview`");
    }

    let storage = app.storage()?;
    let id = game.game.id;
    let head = storage.head(id).await?;
    let head_id = head.as_ref().map(|v| v.id);
    let previous = last_synced_files(storage.as_ref(), id, game.last_synced).await?;
    let changes = diff(&previous, &report.snapshot.files);

    if head_id != game.last_synced {
        let head = head.context("the version this device last synced is gone")?;
        bail!(
            "the latest backup ({}, made {}) is newer than what this device last synced, so \
             backing up now could overwrite it. Restore it first with `firekeeper restore {}`; \
             your current files are copied to the recovery folder before anything changes",
            short_version(head.id),
            head.created_at,
            query
        );
    }
    if changes.is_empty() {
        println!("Nothing to back up: the saves match the latest backup.");
        return Ok(());
    }

    let missing = storage.missing_blobs(&report.snapshot.hashes()).await?;
    let upload_size: u64 = report
        .snapshot
        .files
        .iter()
        .filter(|f| missing.contains(&f.hash))
        .map(|f| f.size)
        .sum();
    println!(
        "{} added, {} changed, {} removed, {} unchanged; {} new blob(s), {}.",
        changes.added.len(),
        changes.changed.len(),
        changes.removed.len(),
        changes.unchanged.len(),
        missing.len(),
        human_size(upload_size)
    );
    if dry_run {
        println!("Dry run: nothing was uploaded.");
        return Ok(());
    }

    let mut uploaded: Vec<Hash> = Vec::new();
    for (file, disk) in report.snapshot.files.iter().zip(&report.disk_paths) {
        if !missing.contains(&file.hash) || uploaded.contains(&file.hash) {
            continue;
        }
        upload(storage.as_ref(), file.hash, disk).await?;
        uploaded.push(file.hash);
    }

    let version = SaveVersion {
        id: VersionId::generate(),
        game: id,
        device: app.library.device(),
        parent: game.last_synced,
        size: report.snapshot.total_size,
        manifest: report.snapshot.files,
        created_at: Timestamp::now(),
        pinned: false,
    };
    let version_id = version.id;
    match storage.commit(version).await? {
        CommitOutcome::Committed => {}
        CommitOutcome::Conflict { head } => bail!(
            "another backup ({}) was made while this one was uploading; nothing was \
             committed. Restore it or try again",
            short_version(head.id)
        ),
    }
    app.library.find_mut(query)?.last_synced = Some(version_id);
    app.library.save()?;
    println!("Backed up as version {}.", short_version(version_id));
    Ok(())
}

async fn upload(storage: &dyn StorageBackend, hash: Hash, disk: &Path) -> Result<()> {
    let file = tokio::fs::File::open(disk)
        .await
        .with_context(|| format!("cannot read {}", disk.display()))?;
    storage
        .put_blob(hash, Box::pin(file))
        .await
        .with_context(|| {
            format!(
                "cannot upload {} (did it change? try again)",
                disk.display()
            )
        })
}

/// `restore`.
pub async fn restore(
    app: &mut App,
    query: &str,
    version: Option<&str>,
    dry_run: bool,
    keep_extra: bool,
) -> Result<()> {
    let game = app.library.find(query)?;
    let Some(spec) = &game.game.save_spec else {
        bail!("{:?} has no save locations yet", game.game.title);
    };
    let storage = app.storage()?;
    let versions = storage.list_versions(game.game.id).await?;
    let Some(head) = versions.first() else {
        bail!("{:?} has no backups yet", game.game.title);
    };
    let target = match version {
        Some(q) => find_version(&versions, q)?,
        None => head,
    };
    let head_id = head.id;
    let ctx = path_context(game)?;
    let options = RestoreOptions {
        remove_extra_files: !keep_extra,
        windows_names: windows_names(game),
    };
    let plan = match plan_restore(target, spec, &ctx, &options) {
        Ok(plan) => plan,
        Err(RestoreError::NeedsUser(problems)) => {
            for problem in &problems {
                eprintln!("  {}", describe(problem));
            }
            bail!("the restore was refused; nothing was changed");
        }
        Err(err) => return Err(err.into()),
    };

    println!("Restoring version {}:", short_version(target.id));
    for file in &plan.files {
        let verb = match file.action {
            FileAction::Create => "create   ",
            FileAction::Overwrite => "overwrite",
            FileAction::Unchanged => continue,
        };
        println!("  {verb} {}", file.target.display());
    }
    for path in &plan.removals {
        println!("  remove    {}", path.display());
    }
    let unchanged = plan
        .files
        .iter()
        .filter(|f| f.action == FileAction::Unchanged)
        .count();
    println!("  ({unchanged} file(s) already match)");
    if dry_run {
        println!("Dry run: nothing was changed.");
        return Ok(());
    }

    let recovery_root = app.recovery_root();
    let report =
        firekeeper_saves::restore::restore(&plan, storage.as_ref(), &recovery_root).await?;

    // Restoring the latest version means this device is in sync with it.
    // Restoring an older one makes it the content of the next backup, on top
    // of the latest version.
    app.library.find_mut(query)?.last_synced = Some(head_id);
    app.library.save()?;

    match report.recovery {
        Some(recovery) => {
            println!(
                "Done: {} written, {} removed.",
                report.written, report.removed
            );
            println!("The previous files are in {}", recovery.display());
            println!("Undo with `firekeeper undo {}`", recovery.display());
        }
        None => println!("Nothing to change: the files already match."),
    }
    if target.id != head_id {
        println!("This is an older version; your next backup will make it the latest one.");
    }
    Ok(())
}

fn describe(problem: &Problem) -> String {
    match problem {
        Problem::NotApplicable { root } => {
            format!("{root} does not exist on this device")
        }
        Problem::InvalidRoot { root, reason } => format!("{root} is invalid: {reason}"),
        Problem::OutsideSaveSpec { target } => {
            format!("{} is outside this game's save locations", target.display())
        }
        Problem::Symlink { path } => format!("{} is a symlink", path.display()),
        Problem::NotAFile { target } => {
            format!("{} is a folder, not a file", target.display())
        }
        Problem::WindowsName { target, reason } => {
            format!("{}: {reason}", target.display())
        }
        Problem::CaseCollision { first, second } => format!(
            "{} and {} differ only by case",
            first.display(),
            second.display()
        ),
        other => format!("{other:?}"),
    }
}

/// `undo`.
pub async fn undo(app: &App, recovery: &str, dry_run: bool) -> Result<()> {
    let root = app.recovery_root();
    let dir = find_recovery(&root, recovery)?;
    let info = read_recovery(&dir).await?;
    println!("{} ({}):", info.reason, info.created_at);
    for path in &info.restores {
        println!("  put back  {}", path.display());
    }
    for path in &info.removes {
        println!("  remove    {}", path.display());
    }
    if dry_run {
        println!("Dry run: nothing was changed.");
        return Ok(());
    }
    let report = undo_restore(&dir, &root).await?;
    println!(
        "Done: {} written, {} removed.",
        report.written, report.removed
    );
    if let Some(recovery) = report.recovery {
        println!(
            "The files you had before the undo are in {}",
            recovery.display()
        );
    }
    Ok(())
}

/// A recovery folder given as a path, or as its name under the recovery
/// root.
fn find_recovery(root: &Path, query: &str) -> Result<PathBuf> {
    let as_path = PathBuf::from(query);
    if as_path.join("recovery.json").is_file() {
        return Ok(as_path);
    }
    let mut found = Vec::new();
    if let Ok(games) = std::fs::read_dir(root) {
        for game in games.flatten() {
            let candidate = game.path().join(query);
            if candidate.join("recovery.json").is_file() {
                found.push(candidate);
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => bail!("no recovery folder {query:?} in {}", root.display()),
        _ => bail!("{query:?} matches several recovery folders; give the full path"),
    }
}

/// `history`.
pub async fn history(app: &App, query: &str) -> Result<()> {
    let game = app.library.find(query)?;
    let storage = app.storage()?;
    let versions = storage.list_versions(game.game.id).await?;
    if versions.is_empty() {
        println!("{:?} has no backups yet.", game.game.title);
        return Ok(());
    }
    println!(
        "{:<10} {:<31} {:<12} {:>6} {:>10}  NOTES",
        "VERSION", "CREATED", "DEVICE", "FILES", "SIZE"
    );
    let device = app.library.device();
    for (i, v) in versions.iter().enumerate() {
        let mut notes = Vec::new();
        if i == 0 {
            notes.push("latest");
        }
        if Some(v.id) == game.last_synced {
            notes.push("synced here");
        }
        if v.pinned {
            notes.push("pinned");
        }
        let from = if v.device == device {
            "this device".to_owned()
        } else {
            crate::library::short_id(&v.device.to_string()).to_owned()
        };
        println!(
            "{:<10} {:<31} {:<12} {:>6} {:>10}  {}",
            short_version(v.id),
            v.created_at.to_string(),
            from,
            v.manifest.len(),
            human_size(v.size),
            notes.join(", ")
        );
    }
    Ok(())
}

/// `pin` and `unpin`.
pub async fn set_pinned(app: &App, query: &str, version: &str, pinned: bool) -> Result<()> {
    let game = app.library.find(query)?;
    let storage = app.storage()?;
    let versions = storage.list_versions(game.game.id).await?;
    let target = find_version(&versions, version)?;
    storage.set_pinned(game.game.id, target.id, pinned).await?;
    println!(
        "Version {} is {}.",
        short_version(target.id),
        if pinned { "pinned" } else { "unpinned" }
    );
    Ok(())
}

//! `firekeeper pending`, `pending resolve` and `watch`: save files changed
//! outside Firekeeper. See [`crate::pending`] for what each choice does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use firekeeper_core::GameId;
use firekeeper_saves::restore::{RestoreError, UndoOptions, undo_restore};

use crate::app::{App, path_context, short_version};
use crate::commands::launch::is_unavailable;
use crate::commands::sync;
use crate::library::{LibraryGame, short_id};
use crate::pending::{PendingStore, changed_outside, current_files, digest, kept_root};

/// What to do with a pending save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Choice {
    /// Back up this PC's files as the latest version.
    OverwriteCloud,
    /// Restore the latest backup; this PC's files go to a recovery folder.
    OverwriteLocal,
    /// Lose nothing and decide later.
    KeepBoth,
    /// Leave everything as it is.
    Cancel,
}

/// What [`apply`] left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The pending save is gone.
    Resolved,
    /// Kept aside; still pending.
    StillPending,
    /// Nothing was done.
    Cancelled,
}

/// Records how Firekeeper leaves `query`'s save files, so later changes
/// can be told apart from its own.
pub fn remember_local_state(app: &mut App, query: &str) -> Result<()> {
    let state = current_files(app.library.find(query)?)?.map(|files| digest(&files));
    app.library.find_mut(query)?.local_state = state;
    app.library.save()
}

/// Looks for save files `game` had changed outside Firekeeper, and records
/// a pending save if there are. Returns whether the game has one now.
pub async fn detect(app: &App, store: &mut PendingStore, game: &LibraryGame) -> Result<bool> {
    if store.get(game.game.id).is_some() {
        return Ok(true);
    }
    let Some(current) = current_files(game)? else {
        return Ok(false);
    };
    if game.local_state.is_none() {
        return Ok(false);
    }
    let storage = app.storage()?;
    let synced = sync::last_synced_files(storage.as_ref(), game.game.id, game.last_synced).await?;
    if !changed_outside(game, &current, &synced) {
        return Ok(false);
    }
    store.record(game.game.id, game.last_synced);
    store.save()?;
    Ok(true)
}

/// `pending`: lists pending saves, after looking for new ones.
pub async fn list(app: &App) -> Result<()> {
    let mut store = PendingStore::open(&app.locations.data_dir)?;
    for game in app.library.games() {
        match detect(app, &mut store, game).await {
            Ok(_) => {}
            Err(err) if is_unavailable(&err) => {
                println!("(The server cannot be reached; only saves already noticed are listed.)");
                break;
            }
            Err(err) => return Err(err),
        }
    }
    if store.all().is_empty() {
        println!("No pending saves.");
        return Ok(());
    }
    for pending in store.all() {
        let title = title_of(app, pending.game);
        println!("{title} (noticed {})", pending.detected_at);
        match &pending.kept {
            None => println!("  The save files on this PC changed outside Firekeeper."),
            Some(folder) => println!(
                "  This PC's files are kept aside in {}; the PC has the latest backup.",
                folder.display()
            ),
        }
    }
    println!(
        "\nDecide with `firekeeper pending resolve <game> overwrite-cloud|overwrite-local|keep-both`."
    );
    Ok(())
}

/// `pending resolve <game> <choice>`.
pub async fn resolve(app: &mut App, query: &str, choice: Choice, dry_run: bool) -> Result<()> {
    let game = app.library.find(query)?.clone();
    let mut store = PendingStore::open(&app.locations.data_dir)?;
    if !detect(app, &mut store, &game).await? {
        bail!(
            "{:?} has no pending save: its files match what Firekeeper last synced",
            game.game.title
        );
    }
    apply(app, query, &mut store, choice, dry_run).await?;
    Ok(())
}

/// Carries out `choice` for `query`'s pending save.
pub async fn apply(
    app: &mut App,
    query: &str,
    store: &mut PendingStore,
    choice: Choice,
    dry_run: bool,
) -> Result<Outcome> {
    let game = app.library.find(query)?.clone();
    let id = game.game.id;
    let Some(pending) = store.get(id).cloned() else {
        bail!("{:?} has no pending save", game.game.title);
    };
    match choice {
        Choice::Cancel => {
            println!("Left as it is; the save is still pending.");
            Ok(Outcome::Cancelled)
        }
        Choice::OverwriteLocal => {
            println!("Overwrite local: restoring the latest backup.");
            sync::restore(app, query, None, dry_run, false, true).await?;
            if dry_run {
                return Ok(Outcome::StillPending);
            }
            finish(app, store, id)?;
            println!("The pending save is resolved.");
            Ok(Outcome::Resolved)
        }
        Choice::OverwriteCloud => {
            let head = app.storage()?.head(id).await?;
            if let Some(kept) = &pending.kept {
                if dry_run {
                    println!("Would put back this PC's files from {}.", kept.display());
                } else {
                    put_back(app, &game, kept).await?;
                }
            }
            if dry_run {
                println!(
                    "Would back up this PC's files on top of the latest backup{}.",
                    head.as_ref()
                        .map(|h| format!(" ({})", short_version(h.id)))
                        .unwrap_or_default()
                );
                println!("Dry run: nothing was changed.");
                return Ok(Outcome::StillPending);
            }
            println!("Overwrite cloud: backing up this PC's files as the latest version.");
            backup_on_top(app, query, head.map(|h| h.id)).await?;
            finish(app, store, id)?;
            println!("The pending save is resolved.");
            Ok(Outcome::Resolved)
        }
        Choice::KeepBoth => {
            keep_both(app, query, store, &game, pending.kept.as_deref(), dry_run).await
        }
    }
}

async fn keep_both(
    app: &mut App,
    query: &str,
    store: &mut PendingStore,
    game: &LibraryGame,
    kept: Option<&Path>,
    dry_run: bool,
) -> Result<Outcome> {
    let id = game.game.id;
    if let Some(kept) = kept {
        println!(
            "Keep both: this PC's files are already kept aside in {}; the save stays pending.",
            kept.display()
        );
        return Ok(Outcome::StillPending);
    }
    let storage = app.storage()?;
    let head = storage.head(id).await?.map(|h| h.id);
    if head == game.last_synced {
        // Nothing newer anywhere else: both are kept by backing up on top
        // and pinning the backup this PC's files started from.
        if dry_run {
            println!(
                "Keep both: would back up this PC's files on top of the latest backup and pin \
                 that backup.\nDry run: nothing was changed."
            );
            return Ok(Outcome::StillPending);
        }
        if let Some(base) = game.last_synced {
            storage.set_pinned(id, base, true).await?;
            println!(
                "Keep both: pinned {} (the backup before these changes), so it is never pruned.",
                short_version(base)
            );
        }
        sync::backup(app, query, false).await?;
        finish(app, store, id)?;
        return Ok(Outcome::Resolved);
    }

    // Another device backed up: play its version, keep this PC's aside.
    println!("Keep both: restoring the latest backup and keeping this PC's files aside.");
    let recovery = sync::restore(app, query, None, dry_run, false, true).await?;
    if dry_run {
        return Ok(Outcome::StillPending);
    }
    match recovery {
        Some(folder) => {
            let name = folder
                .file_name()
                .context("the recovery folder has no name")?
                .to_owned();
            let target = kept_root(&app.locations.data_dir)
                .join(id.to_string())
                .join(name);
            move_dir(&folder, &target)?;
            store.set_kept(id, target.clone());
            store.save()?;
            println!(
                "This PC's files are kept in {}. The save stays pending: \
                 `firekeeper pending resolve {query} overwrite-cloud` puts them back and backs \
                 them up; `overwrite-local` lets them go.",
                target.display()
            );
            Ok(Outcome::StillPending)
        }
        None => {
            // Nothing was replaced, so this PC had nothing of its own.
            finish(app, store, id)?;
            Ok(Outcome::Resolved)
        }
    }
}

/// Backs up this PC's files on top of `head`, whatever this PC last synced.
async fn backup_on_top(
    app: &mut App,
    query: &str,
    head: Option<firekeeper_core::VersionId>,
) -> Result<()> {
    let previous = app.library.find(query)?.last_synced;
    app.library.find_mut(query)?.last_synced = head;
    app.library.save()?;
    if let Err(err) = sync::backup(app, query, false).await {
        app.library.find_mut(query)?.last_synced = previous;
        app.library.save()?;
        return Err(err);
    }
    Ok(())
}

/// Puts the files kept aside back into the save folders. The current ones
/// go to a new recovery folder first.
async fn put_back(app: &App, game: &LibraryGame, kept: &Path) -> Result<()> {
    let Some(spec) = &game.game.save_spec else {
        bail!("{:?} has no save locations", game.game.title);
    };
    let ctx = path_context(game)?;
    let options = UndoOptions {
        spec: Some((spec, &ctx)),
        allow_outside_root: true,
        allow_uncovered: false,
    };
    match undo_restore(kept, &app.recovery_root(), &options).await {
        Ok(report) => {
            println!(
                "Put back this PC's files from {} ({} written, {} removed).",
                kept.display(),
                report.written,
                report.removed
            );
            Ok(())
        }
        Err(RestoreError::NeedsUser(problems)) => bail!(
            "cannot put back the kept files ({} problem(s), such as changed save locations); \
             nothing was changed. They are still in {}",
            problems.len(),
            kept.display()
        ),
        Err(err) => Err(err.into()),
    }
}

/// Drops the pending save. Files kept aside move to the recovery folder,
/// where `undo` can still bring them back and `prune` eventually removes
/// them.
fn finish(app: &App, store: &mut PendingStore, game: GameId) -> Result<()> {
    if let Some(pending) = store.remove(game) {
        if let Some(kept) = pending.kept.filter(|k| k.exists()) {
            let name = kept.file_name().context("the kept folder has no name")?;
            let target = app.recovery_root().join(game.to_string()).join(name);
            move_dir(&kept, &target)?;
            println!(
                "The files that were kept aside are now in {} (`firekeeper undo` can bring them back).",
                target.display()
            );
        }
    }
    store.save()
}

/// Moves a folder, copying across file systems if needed.
fn move_dir(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_dir(from, to)?;
    std::fs::remove_dir_all(from).with_context(|| format!("cannot remove {}", from.display()))
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("cannot create {}", to.display()))?;
    for entry in
        std::fs::read_dir(from).with_context(|| format!("cannot read {}", from.display()))?
    {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)
                .with_context(|| format!("cannot copy to {}", target.display()))?;
        }
    }
    Ok(())
}

fn title_of(app: &App, game: GameId) -> String {
    app.library
        .games()
        .iter()
        .find(|g| g.game.id == game)
        .map(|g| g.game.title.clone())
        .unwrap_or_else(|| {
            format!(
                "(game {} no longer in the library)",
                short_id(&game.to_string())
            )
        })
}

/// The marker a running `launch` leaves for each game, holding its process
/// ID, so `watch` does not take a game being played for a pending save.
pub fn running_marker(app: &App, game: GameId) -> PathBuf {
    app.locations
        .data_dir
        .join("running")
        .join(game.to_string())
}

/// Whether a `launch` of `game` is running now.
fn is_being_played(app: &App, game: GameId) -> bool {
    std::fs::read_to_string(running_marker(app, game))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .is_some_and(firekeeper_launcher::process_exists)
}

/// `watch`: looks for save files changed outside Firekeeper every
/// `interval`, and records a pending save once a game's files have stayed
/// the same for one whole interval (the game is done writing). `once`
/// looks a single time, without waiting for the files to settle.
pub async fn watch(app: &App, interval: Duration, once: bool) -> Result<()> {
    if !once {
        println!(
            "Watching {} game(s) for saves changed outside Firekeeper, every {} s. Ctrl+C stops.",
            app.library
                .games()
                .iter()
                .filter(|g| g.game.save_spec.is_some())
                .count(),
            interval.as_secs()
        );
    }
    let mut last_seen: HashMap<GameId, String> = HashMap::new();
    loop {
        // Read again every round: `launch`, `backup` and `restore` record how
        // they leave the files, which must not count as outside changes.
        let library = crate::library::Library::open(&app.locations.library_file)?;
        let mut store = PendingStore::open(&app.locations.data_dir)?;
        for game in library.games() {
            let id = game.game.id;
            if store.get(id).is_some() || is_being_played(app, id) {
                continue;
            }
            let Some(files) = current_files(game)? else {
                continue;
            };
            let now = digest(&files);
            let settled = once || last_seen.get(&id) == Some(&now);
            last_seen.insert(id, now);
            if !settled {
                continue;
            }
            match detect(app, &mut store, game).await {
                Ok(true) => println!(
                    "Pending save: {} changed outside Firekeeper. See `firekeeper pending`.",
                    game.game.title
                ),
                Ok(false) => {}
                Err(err) if is_unavailable(&err) => {
                    eprintln!("The server cannot be reached; checking again later.");
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        if once {
            return Ok(());
        }
        std::thread::sleep(interval);
    }
}

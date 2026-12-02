//! `firekeeper launch`: sync, play, sync.
//!
//! 1. Fetch the latest backup and compare the save files with the version
//!    this device last synced.
//! 2. Server newer, no local changes: restore it (the current files go to a
//!    recovery folder first). Both changed: stop, start nothing, explain.
//! 3. Start the game with its runner and wait until its whole process tree
//!    has exited.
//! 4. Back up the save files, committing on top of the version the game
//!    started from.
//!
//! If the server cannot be reached (or with `--offline`), the game starts
//! anyway and the backup waits: the next `launch` or `backup` uploads it.
//!
//! With a server, the game's soft lock is taken while it runs. If another
//! device holds it, the user is warned, but the game still starts: that
//! device may have crashed.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use firekeeper_core::{LaunchSpec, Runner, RunnerConfig};
use firekeeper_launcher::{NativeRunner, ProtonRunner, WineRunner};
use firekeeper_saves::snapshot::{ScanOptions, diff, scan};

use crate::app::{App, path_context, short_version};
use crate::commands::sync;
use crate::library::LibraryGame;

/// Options for `launch`.
pub struct LaunchOptions {
    /// Do not contact the storage before or after playing.
    pub offline: bool,
    /// Show what would happen; start nothing and change nothing.
    pub dry_run: bool,
    /// Extra arguments for the game.
    pub args: Vec<String>,
}

/// What the check before launching found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Before {
    /// Ready to play (after restoring, if the server was newer).
    Ready,
    /// The server could not be reached.
    Offline,
}

/// `launch <game> [-- args]`.
pub async fn launch(app: &mut App, query: &str, options: LaunchOptions) -> Result<()> {
    let game = app.library.find(query)?.clone();
    let title = game.game.title.clone();
    let spec = launch_spec(&game, options.args)?;
    let runner = runner_for(&game.runner);
    let synced = game.game.save_spec.is_some();

    let mut offline = options.offline;
    if !synced {
        println!(
            "{title:?} has no save locations, so its saves are not synced. Set them with \
             `firekeeper saves detect` or `saves set`."
        );
    } else if options.offline {
        println!("Playing offline (--offline): the saves are not checked or backed up.");
    } else if check_before(app, query, &game, options.dry_run).await? == Before::Offline {
        offline = true;
    }

    if options.dry_run {
        println!(
            "Would start {} with the {} runner, wait until it exits{}.",
            spec.executable.display(),
            runner.id(),
            if synced && !options.offline {
                ", then back up the saves"
            } else {
                ""
            }
        );
        println!("Dry run: nothing was changed or started.");
        return Ok(());
    }

    let lock = if synced && !offline {
        take_lock(app, &game).await
    } else {
        None
    };
    println!("Starting {title}. Keep this window open: the saves are backed up when it exits.");
    let exit = match runner.launch(&spec) {
        Ok(running) => running.wait().await,
        Err(err) => Err(err),
    };
    let exit = match exit {
        Ok(exit) => exit,
        Err(err) => {
            release_lock(lock, &game).await;
            return Err(err).with_context(|| format!("cannot run {}", spec.executable.display()));
        }
    };
    match exit.code {
        Some(code) => println!("{title} exited (code {code})."),
        None => println!("{title} exited."),
    }

    if !synced {
        return Ok(());
    }
    if options.offline {
        println!(
            "Offline: the saves were not backed up. `firekeeper backup {query}` (or the next \
             launch) uploads them."
        );
        return Ok(());
    }
    let result = after_exit(app, query, offline).await;
    release_lock(lock, &game).await;
    result
}

/// Takes the game's soft lock on the server, warning if another device
/// holds it. Never stops the launch: on any error there is just no lock.
async fn take_lock(
    app: &App,
    game: &LibraryGame,
) -> Option<firekeeper_storage_server::ServerStorage> {
    let server = app.server().ok().flatten()?;
    match server.take_lock(game.game.id).await {
        Ok(None) => {}
        Ok(Some(other)) => {
            let who = other
                .name
                .map(|name| format!("{name:?}"))
                .unwrap_or_else(|| "another device".to_owned());
            eprintln!(
                "Warning: {who} started {:?} at {} and has not reported that it stopped. If it \
                 is still playing there, quit it first, or the two sessions' saves will \
                 conflict. Starting anyway, in case that device crashed.",
                game.game.title, other.since
            );
        }
        // A server without locks, or a hiccup: play without one.
        Err(_) => return None,
    }
    Some(server)
}

/// Releases a lock taken by [`take_lock`].
async fn release_lock(
    server: Option<firekeeper_storage_server::ServerStorage>,
    game: &LibraryGame,
) {
    if let Some(server) = server {
        // If this fails, the lock goes stale on its own after 12 hours;
        // until then another device only gets a warning.
        let _ = server.release_lock(game.game.id).await;
    }
}

/// The launch description for a library game.
fn launch_spec(game: &LibraryGame, args: Vec<String>) -> Result<LaunchSpec> {
    let Some(executable) = game.executable.clone() else {
        bail!(
            "{:?} has no executable on this device; add it with `firekeeper game add \
             {:?} --exe <FILE> --id {}` after `game remove` (its backups are kept)",
            game.game.title,
            game.game.title,
            game.game.id
        );
    };
    if let RunnerConfig::Proton { proton, .. } = &game.runner {
        if proton.as_os_str().is_empty() {
            bail!(
                "{:?} runs through Proton but has no Proton build; add it again with \
                 `--proton-build <folder holding the proton script>` (after `game remove`; \
                 its backups are kept)",
                game.game.title
            );
        }
    }
    Ok(LaunchSpec {
        executable,
        args,
        env: BTreeMap::new(),
        working_dir: None,
        runner: game.runner.clone(),
    })
}

/// The runner for a game's runner config.
fn runner_for(config: &RunnerConfig) -> Box<dyn Runner> {
    match config {
        RunnerConfig::Native => Box::new(NativeRunner::new()),
        RunnerConfig::Proton { .. } => Box::new(ProtonRunner::new()),
        RunnerConfig::Wine { .. } => Box::new(WineRunner::new()),
    }
}

/// Before playing: restore a newer backup, or stop on a conflict.
async fn check_before(
    app: &mut App,
    query: &str,
    game: &LibraryGame,
    dry_run: bool,
) -> Result<Before> {
    match compare(app, game).await {
        Ok(Compare::UpToDate { local_changes }) => {
            if local_changes {
                println!(
                    "This PC has save changes that were never backed up; they are backed up \
                     after you play."
                );
            } else {
                println!("Saves are up to date.");
            }
            Ok(Before::Ready)
        }
        Ok(Compare::ServerNewer {
            head,
            local_changes: false,
        }) => {
            println!(
                "A newer backup ({}, made {}) is restored first.",
                short_version(head.id),
                head.created_at
            );
            sync::restore(app, query, None, dry_run, false, false).await?;
            Ok(Before::Ready)
        }
        Ok(Compare::ServerNewer { head, .. }) => bail!(
            "both sides have new saves for {title:?}: the latest backup ({version}, made {made}) \
             is newer than what this PC last synced, and the save files here changed since then. \
             Nothing was changed and the game was not started.\n\
             - To play the latest backup: `firekeeper restore {query}` (this PC's files are \
             copied to a recovery folder first), then launch again.\n\
             - To keep this PC's files instead: restore, then `firekeeper undo <the folder it \
             prints>` and `firekeeper backup {query}`; the other backup stays in the history.",
            title = game.game.title,
            version = short_version(head.id),
            made = head.created_at,
        ),
        Err(err) if is_unavailable(&err) => {
            println!(
                "Playing offline: the server cannot be reached ({}). The saves are backed up \
                 when it can be.",
                root_message(&err)
            );
            Ok(Before::Offline)
        }
        Err(err) => Err(err),
    }
}

/// How this PC's saves compare with the storage.
pub enum Compare {
    /// The latest backup is the one this PC last synced (or there is none).
    UpToDate {
        /// The files here changed since.
        local_changes: bool,
    },
    /// Another device backed up since this PC last synced.
    ServerNewer {
        /// The latest backup.
        head: firekeeper_core::SaveVersion,
        /// The files here changed too.
        local_changes: bool,
    },
}

/// Compares the save files with the version this PC last synced, and that
/// version with the latest backup.
pub async fn compare(app: &App, game: &LibraryGame) -> Result<Compare> {
    let Some(spec) = &game.game.save_spec else {
        bail!("{:?} has no save locations", game.game.title);
    };
    let storage = app.storage()?;
    let head = storage.head(game.game.id).await?;
    let ctx = path_context(game)?;
    let current = scan(spec, &ctx, &ScanOptions::default())?;
    let previous =
        sync::last_synced_files(storage.as_ref(), game.game.id, game.last_synced).await?;
    let local_changes = !diff(&previous, &current.snapshot.files).is_empty();
    Ok(match head {
        Some(head) if Some(head.id) != game.last_synced => Compare::ServerNewer {
            head,
            local_changes,
        },
        _ => Compare::UpToDate { local_changes },
    })
}

/// After playing: back up, or explain why not.
async fn after_exit(app: &mut App, query: &str, was_offline: bool) -> Result<()> {
    match sync::backup(app, query, false).await {
        Ok(()) => Ok(()),
        Err(err) if is_unavailable(&err) => {
            println!(
                "The server cannot be reached{}, so the saves stay on this PC for now. The next \
                 `firekeeper launch` or `firekeeper backup {query}` uploads them.",
                if was_offline { " (still)" } else { "" }
            );
            Ok(())
        }
        Err(err) => Err(err.context(
            "the game exited but its saves were not backed up; they are untouched on this PC",
        )),
    }
}

/// Whether the storage could not be reached somewhere in `err`.
pub fn is_unavailable(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<firekeeper_core::Error>(),
            Some(firekeeper_core::Error::Unavailable(_))
        )
    })
}

/// The innermost message of `err`, for one-line notes.
fn root_message(err: &anyhow::Error) -> String {
    err.root_cause().to_string()
}

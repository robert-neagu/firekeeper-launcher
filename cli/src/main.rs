//! `firekeeper`: back up and restore game saves from the terminal.

mod app;
mod commands;
mod config;
mod library;
mod locations;
mod prompt;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

/// Back up and restore game saves.
#[derive(Debug, Parser)]
#[command(name = "firekeeper", version, about)]
struct Cli {
    /// Keep config, library and data under this folder instead of the usual
    /// per-user folders.
    #[arg(long, global = true, env = "FIREKEEPER_HOME", value_name = "DIR")]
    home: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Add, list and remove games.
    #[command(subcommand)]
    Game(GameCommand),
    /// Choose and inspect where a game keeps its saves.
    #[command(subcommand)]
    Saves(SavesCommand),
    /// Add games to Steam as non-Steam shortcuts.
    #[command(subcommand)]
    Steam(SteamCommand),
    /// Back up a game's saves as a new version.
    Backup {
        /// Game title or ID.
        game: String,
        /// Show what would be uploaded without uploading.
        #[arg(long)]
        dry_run: bool,
    },
    /// Restore a version (the latest one if none is given).
    Restore {
        /// Game title or ID.
        game: String,
        /// Version ID or short ID. Default: the latest version.
        version: Option<String>,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
        /// Keep local files the version does not contain, instead of
        /// removing them (they are copied to the recovery folder either way).
        #[arg(long)]
        keep_extra: bool,
        /// Replace local changes that were never backed up without asking
        /// (they are copied to the recovery folder first).
        #[arg(long)]
        yes: bool,
    },
    /// Undo a restore, using the recovery folder it printed.
    Undo {
        /// Recovery folder path, or its name.
        recovery: String,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
        /// Allow a recovery folder outside the recovery root, and files the
        /// game's current save locations no longer cover.
        #[arg(long)]
        force: bool,
    },
    /// List a game's versions, newest first.
    History {
        /// Game title or ID.
        game: String,
    },
    /// Pin a version so it is never cleaned up.
    Pin(VersionArgs),
    /// Developer tools.
    #[command(subcommand, hide = true)]
    Dev(DevCommand),
    /// Delete old versions and recovery folders, as set in config.toml.
    /// Pinned versions and the latest version are always kept.
    Prune {
        /// Game title or ID. Default: every game.
        game: Option<String>,
        /// Show what would be deleted without deleting.
        #[arg(long)]
        dry_run: bool,
    },
    /// Unpin a version.
    Unpin(VersionArgs),
}

#[derive(Debug, Args)]
struct VersionArgs {
    /// Game title or ID.
    game: String,
    /// Version ID or short ID.
    version: String,
}

// `AddArgs` holds several paths, which are larger on Windows. The value is
// parsed once per run, so boxing it would gain nothing.
#[allow(clippy::large_enum_variant)]
/// `steam` subcommands.
#[derive(Debug, Subcommand)]
enum SteamCommand {
    /// Add (or update) a Steam shortcut that runs `firekeeper launch
    /// <game>`, so launching from Steam syncs the saves. Steam must be
    /// closed.
    Add {
        /// Game title or ID.
        game: String,
        /// Steam's folder (the one holding `userdata`), if not found on its own.
        #[arg(long, value_name = "DIR")]
        steam_dir: Option<PathBuf>,
        /// The Steam account: its number in `userdata`, if several use this PC.
        #[arg(long, value_name = "ID")]
        steam_user: Option<String>,
        /// Portrait cover image (600×900).
        #[arg(long, value_name = "FILE")]
        cover: Option<PathBuf>,
        /// Wide capsule image (920×430).
        #[arg(long, value_name = "FILE")]
        wide: Option<PathBuf>,
        /// Hero banner image.
        #[arg(long, value_name = "FILE")]
        hero: Option<PathBuf>,
        /// Logo image.
        #[arg(long, value_name = "FILE")]
        logo: Option<PathBuf>,
        /// Icon image.
        #[arg(long, value_name = "FILE")]
        icon: Option<PathBuf>,
        /// Show what would be written without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum GameCommand {
    /// Add a game to the library.
    Add(Box<commands::game::AddArgs>),
    /// List the games in the library.
    List,
    /// Remove a game from the library. Its backups and save files are not
    /// touched.
    Remove {
        /// Game title or ID.
        game: String,
        /// Show what would be removed without removing it.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DevCommand {
    /// Copy a game's save folders into a sandbox and run the whole backup
    /// and restore cycle on the copies. The originals are only read.
    SandboxCycle(commands::dev::SandboxArgs),
}

#[derive(Debug, Subcommand)]
enum SavesCommand {
    /// Find a game's save locations in the Ludusavi manifest.
    Detect {
        /// Game title or ID.
        game: String,
        /// Choose candidate N from a fuzzy match without being asked.
        #[arg(long, value_name = "N")]
        pick: Option<usize>,
        /// Replace save locations the game already has.
        #[arg(long)]
        replace: bool,
        /// Use the cached manifest only; never download.
        #[arg(long)]
        offline: bool,
    },
    /// Set a game's save locations to these folders or files.
    Set {
        /// Game title or ID.
        game: String,
        /// Folders or files holding the saves.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Only sync files matching this pattern (repeatable).
        #[arg(long, value_name = "GLOB")]
        include: Vec<String>,
        /// Never sync files matching this pattern (repeatable).
        #[arg(long, value_name = "GLOB")]
        exclude: Vec<String>,
        /// Replace save locations the game already has.
        #[arg(long)]
        replace: bool,
    },
    /// List the save files that would be backed up.
    Preview {
        /// Game title or ID.
        game: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("error: cannot start: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cli)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    // Developer tools run before the config and library are loaded, so they
    // never read or write the real ones.
    if let Command::Dev(DevCommand::SandboxCycle(args)) = cli.command {
        return commands::dev::sandbox_cycle(args);
    }
    let home = cli.home.clone();
    let mut app = app::App::load(cli.home)?;
    match cli.command {
        Command::Game(GameCommand::Add(args)) => commands::game::add(&mut app, *args),
        Command::Steam(SteamCommand::Add {
            game,
            steam_dir,
            steam_user,
            cover,
            wide,
            hero,
            logo,
            icon,
            dry_run,
        }) => {
            let options = commands::steam::AddOptions {
                steam_dir,
                steam_user,
                artwork: firekeeper_steam::Artwork {
                    cover,
                    wide,
                    hero,
                    logo,
                    icon,
                },
                dry_run,
                home,
            };
            commands::steam::add(&app, &game, options)
        }
        Command::Game(GameCommand::List) => commands::game::list(&app),
        Command::Game(GameCommand::Remove { game, dry_run }) => {
            commands::game::remove(&mut app, &game, dry_run)
        }
        Command::Saves(SavesCommand::Detect {
            game,
            pick,
            replace,
            offline,
        }) => commands::saves::detect(&mut app, &game, pick, replace, offline).await,
        Command::Saves(SavesCommand::Set {
            game,
            paths,
            include,
            exclude,
            replace,
        }) => commands::saves::set(&mut app, &game, &paths, include, exclude, replace),
        Command::Saves(SavesCommand::Preview { game }) => commands::saves::preview(&app, &game),
        Command::Backup { game, dry_run } => commands::sync::backup(&mut app, &game, dry_run).await,
        Command::Restore {
            game,
            version,
            dry_run,
            keep_extra,
            yes,
        } => {
            commands::sync::restore(
                &mut app,
                &game,
                version.as_deref(),
                dry_run,
                keep_extra,
                yes,
            )
            .await
        }
        Command::Undo {
            recovery,
            dry_run,
            force,
        } => commands::sync::undo(&app, &recovery, dry_run, force).await,
        Command::History { game } => commands::sync::history(&app, &game).await,
        Command::Prune { game, dry_run } => {
            commands::sync::prune(&app, game.as_deref(), dry_run).await
        }
        Command::Dev(_) => unreachable!("handled above"),
        Command::Pin(args) => {
            commands::sync::set_pinned(&app, &args.game, &args.version, true).await
        }
        Command::Unpin(args) => {
            commands::sync::set_pinned(&app, &args.game, &args.version, false).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn arguments_are_well_formed() {
        Cli::command().debug_assert();
    }
}

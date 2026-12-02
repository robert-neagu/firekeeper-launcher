//! `firekeeper game …`

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use firekeeper_core::{Game, GameId, GameKind, RunnerConfig, SaveSource, Timestamp};

use crate::app::{App, absolute};
use crate::library::{LibraryGame, short_id};

/// Arguments of `game add`.
#[derive(Debug, Args)]
pub struct AddArgs {
    /// The game's title.
    title: String,
    /// Install folder (used for `<root>` save paths).
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,
    /// The program `firekeeper launch` starts.
    #[arg(long, value_name = "FILE")]
    exe: Option<PathBuf>,
    /// Runs through Proton with this compatibility data folder (the one
    /// containing `pfx`).
    #[arg(long, value_name = "DIR", conflicts_with = "wine")]
    proton: Option<PathBuf>,
    /// The Proton build to run with (the folder holding `proton`); needed
    /// by `firekeeper launch`.
    #[arg(long, value_name = "DIR", requires = "proton")]
    proton_build: Option<PathBuf>,
    /// Runs through Wine with this prefix (`WINEPREFIX`).
    #[arg(long, value_name = "DIR")]
    wine: Option<PathBuf>,
    /// The Wine binary (default: `wine` from PATH).
    #[arg(long, value_name = "FILE", requires = "wine")]
    wine_binary: Option<PathBuf>,
    /// Use an existing game ID, to share save history with another device.
    #[arg(long, value_name = "ID")]
    id: Option<GameId>,
}

/// `game add`.
pub fn add(app: &mut App, args: AddArgs) -> Result<()> {
    let optional = |p: Option<PathBuf>| p.map(|p| absolute(&p)).transpose();
    let runner = match (optional(args.proton)?, optional(args.wine)?) {
        (Some(prefix), _) => RunnerConfig::Proton {
            proton: optional(args.proton_build)?.unwrap_or_default(),
            prefix,
        },
        (None, Some(prefix)) => RunnerConfig::Wine {
            wine: optional(args.wine_binary)?,
            prefix,
        },
        (None, None) => RunnerConfig::Native,
    };
    let game = Game {
        id: args.id.unwrap_or_else(GameId::generate),
        title: args.title.trim().to_owned(),
        kind: GameKind::Native,
        save_spec: None,
        cover: None,
        created_at: Timestamp::now(),
    };
    anyhow::ensure!(!game.title.is_empty(), "the title is empty");
    let id = game.id;
    let title = game.title.clone();
    app.library.add(LibraryGame {
        game,
        root: optional(args.root)?,
        executable: optional(args.exe)?,
        runner,
        last_synced: None,
        local_state: None,
    })?;
    app.library.save()?;
    println!("Added {title:?} ({id}).");
    println!(
        "Next: `firekeeper saves detect {}` or `firekeeper saves set {} <folders>`.",
        short_id(&id.to_string()),
        short_id(&id.to_string())
    );
    Ok(())
}

/// `game list`.
pub fn list(app: &App) -> Result<()> {
    let games = app.library.games();
    if games.is_empty() {
        println!("The library is empty. Add a game with `firekeeper game add <title>`.");
        return Ok(());
    }
    println!("{:<10} {:<12} {:<10} TITLE", "ID", "SAVES", "RUNNER");
    for g in games {
        let saves = match g.game.save_spec.as_ref().map(|s| &s.source) {
            None => "not set",
            Some(SaveSource::Manifest { .. }) => "manifest",
            Some(SaveSource::Manual) => "manual",
            Some(SaveSource::EmulatorProfile { .. }) => "emulator",
        };
        let runner = match g.runner {
            RunnerConfig::Native => "native",
            RunnerConfig::Proton { .. } => "proton",
            RunnerConfig::Wine { .. } => "wine",
        };
        println!(
            "{:<10} {:<12} {:<10} {}",
            short_id(&g.game.id.to_string()),
            saves,
            runner,
            g.game.title
        );
    }
    Ok(())
}

/// `game remove`.
pub fn remove(app: &mut App, query: &str, dry_run: bool) -> Result<()> {
    let game = app.library.find(query)?;
    let (id, title) = (game.game.id, game.game.title.clone());
    if dry_run {
        println!("Would remove {title:?} ({id}) from the library.");
        println!("Its backups and save files would not be touched.");
        return Ok(());
    }
    app.library.remove(id);
    app.library.save()?;
    println!("Removed {title:?} ({id}) from the library.");
    println!("Its backups and save files were not touched; `game add --id {id}` brings it back.");
    Ok(())
}

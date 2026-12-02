//! The Firekeeper desktop app: a window around the same code as the
//! `firekeeper` CLI (the `firekeeper-cli` library).
//!
//! Every command loads the library and config fresh, like one CLI run, on
//! a blocking thread with a small runtime of its own, so the CLI code
//! never has to be `Send` and a long `launch` never blocks the window. The
//! UI gets plain data or an error message; what the CLI prints goes to the
//! app's terminal output for now.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::future::Future;
use std::path::PathBuf;

use clap::ValueEnum;
use firekeeper_cli::app::App;
use firekeeper_cli::commands::launch::{LaunchOptions, is_unavailable};
use firekeeper_cli::commands::pending::{Choice, detect};
use firekeeper_cli::commands::{saves, sync};
use firekeeper_cli::library::{LibraryGame, short_id};
use firekeeper_cli::pending::PendingStore;
use firekeeper_core::{Game, GameId, GameKind, RunnerConfig, SaveSource, Timestamp};
use serde::Serialize;

/// What a command returns to the UI: data, or a message.
type Answer<T> = Result<T, String>;

/// Loads config and library like a CLI run, honouring `FIREKEEPER_HOME`.
fn load() -> anyhow::Result<App> {
    App::load(std::env::var_os("FIREKEEPER_HOME").map(PathBuf::from))
}

fn text(err: anyhow::Error) -> String {
    format!("{err:#}")
}

/// Runs `work` on a blocking thread with its own runtime.
async fn run<T, F, Fut>(work: F) -> Answer<T>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<T>>,
{
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(work())
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(text)
}

/// One game in the library.
#[derive(Debug, Serialize)]
struct GameRow {
    id: String,
    short_id: String,
    title: String,
    runner: String,
    saves: String,
    has_executable: bool,
}

impl GameRow {
    fn of(game: &LibraryGame) -> Self {
        let id = game.game.id.to_string();
        Self {
            short_id: short_id(&id).to_owned(),
            id,
            title: game.game.title.clone(),
            runner: match game.runner {
                RunnerConfig::Native => "native",
                RunnerConfig::Proton { .. } => "proton",
                RunnerConfig::Wine { .. } => "wine",
            }
            .to_owned(),
            saves: match game.game.save_spec.as_ref().map(|s| &s.source) {
                Some(SaveSource::Manifest { .. }) => "manifest",
                Some(SaveSource::Manual) => "manual",
                Some(SaveSource::EmulatorProfile { .. }) => "emulator",
                None => "not set",
            }
            .to_owned(),
            has_executable: game.executable.is_some(),
        }
    }
}

/// One stored version.
#[derive(Debug, Serialize)]
struct VersionRow {
    id: String,
    short_id: String,
    created_at: String,
    this_device: bool,
    files: usize,
    size: u64,
    latest: bool,
    synced_here: bool,
    pinned: bool,
}

/// One pending save.
#[derive(Debug, Serialize)]
struct PendingRow {
    game: String,
    title: String,
    detected_at: String,
    kept: Option<String>,
}

#[tauri::command]
async fn list_games() -> Answer<Vec<GameRow>> {
    run(|| async {
        let app = load()?;
        Ok(app.library.games().iter().map(GameRow::of).collect())
    })
    .await
}

#[tauri::command]
async fn add_game(title: String, executable: Option<String>) -> Answer<GameRow> {
    run(move || async move {
        let mut app = load()?;
        let title = title.trim().to_owned();
        anyhow::ensure!(!title.is_empty(), "the title is empty");
        let executable = executable
            .map(|e| std::path::absolute(PathBuf::from(e)))
            .transpose()?;
        let game = LibraryGame {
            game: Game {
                id: GameId::generate(),
                title,
                kind: GameKind::Native,
                save_spec: None,
                cover: None,
                created_at: Timestamp::now(),
            },
            root: None,
            executable,
            runner: RunnerConfig::Native,
            last_synced: None,
            local_state: None,
        };
        let row = GameRow::of(&game);
        app.library.add(game)?;
        app.library.save()?;
        Ok(row)
    })
    .await
}

#[tauri::command]
async fn set_saves(game: String, paths: Vec<String>) -> Answer<()> {
    run(move || async move {
        let mut app = load()?;
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        saves::set(&mut app, &game, &paths, Vec::new(), Vec::new(), true)
    })
    .await
}

#[tauri::command]
async fn backup(game: String) -> Answer<()> {
    run(move || async move {
        let mut app = load()?;
        sync::backup(&mut app, &game, false).await
    })
    .await
}

#[tauri::command]
async fn restore(game: String, version: Option<String>, replace_unsaved: bool) -> Answer<()> {
    run(move || async move {
        let mut app = load()?;
        sync::restore(
            &mut app,
            &game,
            version.as_deref(),
            false,
            false,
            replace_unsaved,
        )
        .await
        .map(|_| ())
    })
    .await
}

#[tauri::command]
async fn launch(game: String) -> Answer<()> {
    run(move || async move {
        let mut app = load()?;
        let options = LaunchOptions {
            offline: false,
            dry_run: false,
            // No terminal: a pending save is kept both ways, as in the CLI.
            pending: None,
            args: Vec::new(),
        };
        firekeeper_cli::commands::launch::launch(&mut app, &game, options).await
    })
    .await
}

#[tauri::command]
async fn history(game: String) -> Answer<Vec<VersionRow>> {
    run(move || async move {
        let app = load()?;
        let entry = app.library.find(&game)?;
        let versions = app.storage()?.list_versions(entry.game.id).await?;
        let device = app.library.device();
        Ok(versions
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let id = v.id.to_string();
                VersionRow {
                    short_id: short_id(&id).to_owned(),
                    id,
                    created_at: v.created_at.to_string(),
                    this_device: v.device == device,
                    files: v.manifest.len(),
                    size: v.size,
                    latest: i == 0,
                    synced_here: Some(v.id) == entry.last_synced,
                    pinned: v.pinned,
                }
            })
            .collect())
    })
    .await
}

#[tauri::command]
async fn pending() -> Answer<Vec<PendingRow>> {
    run(|| async {
        let app = load()?;
        let mut store = PendingStore::open(&app.locations.data_dir)?;
        for game in app.library.games() {
            match detect(&app, &mut store, game).await {
                Ok(_) => {}
                // Offline: list what is already known.
                Err(err) if is_unavailable(&err) => break,
                Err(err) => return Err(err),
            }
        }
        Ok(store
            .all()
            .iter()
            .map(|p| PendingRow {
                game: p.game.to_string(),
                title: app
                    .library
                    .games()
                    .iter()
                    .find(|g| g.game.id == p.game)
                    .map(|g| g.game.title.clone())
                    .unwrap_or_default(),
                detected_at: p.detected_at.to_string(),
                kept: p.kept.as_ref().map(|k| k.display().to_string()),
            })
            .collect())
    })
    .await
}

#[tauri::command]
async fn resolve_pending(game: String, choice: String) -> Answer<()> {
    run(move || async move {
        let choice = Choice::from_str(&choice, false)
            .map_err(|_| anyhow::anyhow!("unknown choice {choice:?}"))?;
        let mut app = load()?;
        firekeeper_cli::commands::pending::resolve(&mut app, &game, choice, false).await
    })
    .await
}

fn main() {
    // The window cannot answer terminal questions; the CLI's non-interactive
    // rules apply (refuse, or keep both for pending saves).
    firekeeper_cli::prompt::disable();
    let result = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            list_games,
            add_game,
            set_saves,
            backup,
            restore,
            launch,
            history,
            pending,
            resolve_pending
        ])
        .run(tauri::generate_context!());
    if let Err(err) = result {
        eprintln!("Firekeeper could not start: {err}");
        std::process::exit(1);
    }
}

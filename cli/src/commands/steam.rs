//! `firekeeper steam add`: a non-Steam shortcut that runs
//! `firekeeper launch <game>`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use firekeeper_steam::{Artwork, ShortcutRequest, SteamInstall, apply, find_installs, plan};

use crate::app::{App, absolute};
use crate::library::short_id;

/// Test hook: `1` or `0` overrides the check for a running Steam client.
pub const STEAM_RUNNING_ENV: &str = "FIREKEEPER_STEAM_RUNNING";

/// Options for `steam add`.
pub struct AddOptions {
    /// Steam's folder, instead of looking in the usual places.
    pub steam_dir: Option<PathBuf>,
    /// The Steam account (its `userdata` folder number).
    pub steam_user: Option<String>,
    /// Artwork to copy into Steam.
    pub artwork: Artwork,
    /// Show what would change without writing.
    pub dry_run: bool,
    /// The `--home` this run used, passed on to the shortcut.
    pub home: Option<PathBuf>,
}

/// `steam add <game>`.
pub fn add(app: &App, query: &str, options: AddOptions) -> Result<()> {
    let game = app.library.find(query)?;
    let install = choose_install(options.steam_dir.as_deref())?;
    let user = choose_user(&install, options.steam_user.as_deref())?;
    let config = install.root.join("userdata").join(&user).join("config");
    let program = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .context("cannot find the firekeeper program")?;

    let mut args = Vec::new();
    if let Some(home) = &options.home {
        args.push("--home".to_owned());
        args.push(absolute(home)?.display().to_string());
    }
    args.push("launch".to_owned());
    args.push(game.game.id.to_string());
    let artwork = Artwork {
        cover: abs(options.artwork.cover)?,
        wide: abs(options.artwork.wide)?,
        hero: abs(options.artwork.hero)?,
        logo: abs(options.artwork.logo)?,
        icon: abs(options.artwork.icon)?,
    };
    let request = ShortcutRequest {
        title: game.game.title.clone(),
        program,
        args,
        match_key: game.game.id.to_string(),
        flatpak: install.flatpak,
        artwork,
    };
    let plan = plan(&config, &request)?;

    println!(
        "{} {:?} in {} (Steam account {user}{}):",
        if plan.updates.is_some() {
            "Update"
        } else {
            "Add"
        },
        game.game.title,
        plan.shortcuts_file.display(),
        if install.flatpak { ", Flatpak" } else { "" }
    );
    println!("  Exe            {}", plan.exe);
    println!("  Start in       {}", plan.start_dir);
    println!("  Launch options {}", plan.launch_options);
    println!("  App ID         {}", plan.appid);
    for (from, to) in &plan.artwork {
        println!("  artwork        {} → {}", from.display(), to.display());
    }
    if game.executable.is_none() {
        println!(
            "Note: {:?} has no executable yet, so `firekeeper launch` will refuse to start it \
             until one is set.",
            game.game.title
        );
    }
    if install.flatpak {
        println!(
            "Note: Flatpak Steam needs permission to start programs outside its sandbox: \
             `flatpak override --user --talk-name=org.freedesktop.Flatpak com.valvesoftware.Steam`."
        );
    }

    let running = steam_running();
    if options.dry_run {
        if running {
            println!("Steam is running: close it before adding for real.");
        }
        println!("Dry run: nothing was written.");
        return Ok(());
    }
    if running {
        bail!(
            "Steam is running. Exit it completely (Steam menu → Exit; on a Steam Deck, switch to \
             Desktop Mode and exit Steam there) and run this again: Steam rewrites \
             shortcuts.vdf from memory while it runs, which would undo this change"
        );
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
        .to_string();
    let applied = apply(&plan, &stamp)?;
    if let Some(backup) = applied.backup {
        println!(
            "The previous shortcuts.vdf is saved as {}",
            backup.display()
        );
    }
    println!(
        "Done. Start Steam: {:?} is in the library, and starts through `firekeeper launch {}`.",
        game.game.title,
        short_id(&game.game.id.to_string())
    );
    Ok(())
}

fn abs(path: Option<PathBuf>) -> Result<Option<PathBuf>> {
    path.map(|p| absolute(&p)).transpose()
}

fn steam_running() -> bool {
    match std::env::var(STEAM_RUNNING_ENV).as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => firekeeper_steam::steam_is_running(),
    }
}

fn choose_install(steam_dir: Option<&Path>) -> Result<SteamInstall> {
    if let Some(dir) = steam_dir {
        let root = absolute(dir)?;
        if !root.join("userdata").is_dir() {
            bail!(
                "{} has no userdata folder; is it Steam's folder?",
                root.display()
            );
        }
        let flatpak = root
            .components()
            .any(|c| c.as_os_str() == "com.valvesoftware.Steam");
        return Ok(SteamInstall { root, flatpak });
    }
    let home = dirs::home_dir().context("cannot find this user's home folder")?;
    let mut installs = find_installs(&home);
    match installs.len() {
        0 => bail!("Steam was not found; give its folder with --steam-dir"),
        1 => Ok(installs.remove(0)),
        _ => {
            let list: Vec<String> = installs
                .iter()
                .map(|i| format!("  {}", i.root.display()))
                .collect();
            bail!(
                "more than one Steam is installed; choose one with --steam-dir:\n{}",
                list.join("\n")
            )
        }
    }
}

fn choose_user(install: &SteamInstall, given: Option<&str>) -> Result<String> {
    let users = firekeeper_steam::users(&install.root)?;
    if let Some(user) = given {
        if !users.iter().any(|u| u == user) {
            bail!(
                "no Steam account {user} in {}; accounts: {}",
                install.root.display(),
                users.join(", ")
            );
        }
        return Ok(user.to_owned());
    }
    match users.as_slice() {
        [] => bail!(
            "no Steam account has signed in on {}; start Steam and sign in once",
            install.root.display()
        ),
        [only] => Ok(only.clone()),
        many => bail!(
            "several Steam accounts use this PC; choose one with --steam-user ({})",
            many.join(", ")
        ),
    }
}

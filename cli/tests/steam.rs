//! `firekeeper steam add` against made-up Steam folders in a temporary
//! folder. `HOME` points there too, so no real Steam folder is ever found,
//! and `FIREKEEPER_STEAM_RUNNING` stands in for the process check.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use firekeeper_steam::vdf::{self, Value};

struct Pc {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Pc {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        Self { _dir: dir, root }
    }

    fn steam(&self) -> PathBuf {
        self.root.join("Steam")
    }

    fn add_user(&self, user: &str) -> PathBuf {
        let config = self.steam().join("userdata").join(user).join("config");
        fs::create_dir_all(&config).unwrap();
        config
    }

    fn run(&self, running: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_firekeeper"))
            .args(args)
            .env("FIREKEEPER_HOME", self.root.join("fk"))
            .env("FIREKEEPER_TOKEN_FILE", self.root.join("tokens.json"))
            .env("HOME", self.root.join("home"))
            .env("FIREKEEPER_STEAM_RUNNING", running)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run("0", args);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{args:?}\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }

    fn fails(&self, running: &str, args: &[&str]) -> String {
        let out = self.run(running, args);
        assert!(!out.status.success(), "{args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

fn shortcuts(config: &Path) -> Vec<(String, Value)> {
    let entries = vdf::parse(&fs::read(config.join("shortcuts.vdf")).unwrap()).unwrap();
    entries[0].1.as_map().unwrap().clone()
}

fn field(shortcut: &Value, name: &str) -> String {
    shortcut
        .as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| v.as_str())
        .unwrap()
        .to_owned()
}

#[test]
fn a_game_is_added_to_steam_and_updated_in_place() {
    let pc = Pc::new();
    let config = pc.add_user("12345678");
    let added = pc.ok(&["game", "add", "Lantern Keeper"]);
    let id = added
        .split('(')
        .nth(1)
        .unwrap()
        .split(')')
        .next()
        .unwrap()
        .to_owned();
    let steam = pc.steam();
    let steam = steam.to_str().unwrap();

    let dry = pc.ok(&[
        "steam",
        "add",
        "Lantern Keeper",
        "--steam-dir",
        steam,
        "--dry-run",
    ]);
    assert!(dry.contains("Add \"Lantern Keeper\""), "{dry}");
    assert!(dry.contains(&format!("launch {id}")), "{dry}");
    assert!(dry.contains("Dry run: nothing was written."), "{dry}");
    assert!(!config.join("shortcuts.vdf").exists());

    let art = pc.root.join("cover.png");
    fs::write(&art, b"png").unwrap();
    let out = pc.ok(&[
        "steam",
        "add",
        "Lantern Keeper",
        "--steam-dir",
        steam,
        "--cover",
        art.to_str().unwrap(),
    ]);
    assert!(out.contains("Done."), "{out}");
    let list = shortcuts(&config);
    assert_eq!(list.len(), 1);
    let options = field(&list[0].1, "LaunchOptions");
    // The test's own --home (FIREKEEPER_HOME) is passed on to the shortcut.
    assert!(options.contains("--home"), "{options}");
    assert!(options.ends_with(&format!("launch {id}")), "{options}");
    assert_eq!(field(&list[0].1, "AppName"), "Lantern Keeper");
    let grid: Vec<_> = fs::read_dir(config.join("grid")).unwrap().collect();
    assert_eq!(grid.len(), 1);

    // Again: the same shortcut is updated, and the old file is kept.
    let out = pc.ok(&["steam", "add", "Lantern Keeper", "--steam-dir", steam]);
    assert!(out.contains("Update \"Lantern Keeper\""), "{out}");
    assert!(out.contains("previous shortcuts.vdf is saved as"), "{out}");
    assert_eq!(shortcuts(&config).len(), 1);
}

#[test]
fn nothing_is_written_while_steam_runs() {
    let pc = Pc::new();
    let config = pc.add_user("12345678");
    pc.ok(&["game", "add", "Lantern Keeper"]);
    let steam = pc.steam();
    let err = pc.fails(
        "1",
        &[
            "steam",
            "add",
            "Lantern Keeper",
            "--steam-dir",
            steam.to_str().unwrap(),
        ],
    );
    assert!(err.contains("Steam is running"), "{err}");
    assert!(!config.join("shortcuts.vdf").exists());
}

#[test]
fn several_accounts_need_a_choice_and_steam_must_exist() {
    let pc = Pc::new();
    pc.add_user("111");
    pc.add_user("222");
    pc.ok(&["game", "add", "Lantern Keeper"]);
    let steam = pc.steam();
    let steam = steam.to_str().unwrap();
    let err = pc.fails(
        "0",
        &["steam", "add", "Lantern Keeper", "--steam-dir", steam],
    );
    assert!(err.contains("--steam-user (111, 222)"), "{err}");
    pc.ok(&[
        "steam",
        "add",
        "Lantern Keeper",
        "--steam-dir",
        steam,
        "--steam-user",
        "222",
    ]);
    assert!(
        pc.steam()
            .join("userdata/222/config/shortcuts.vdf")
            .exists()
    );
    assert!(
        !pc.steam()
            .join("userdata/111/config/shortcuts.vdf")
            .exists()
    );

    // Without --steam-dir only the (fake, empty) home is searched. Not on
    // Windows, which looks in Program Files: a test must never find a real
    // Steam there.
    if !cfg!(windows) {
        let err = pc.fails("0", &["steam", "add", "Lantern Keeper"]);
        assert!(err.contains("Steam was not found"), "{err}");
    }
}

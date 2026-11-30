//! End-to-end runs of the `firekeeper` binary. Everything lives in
//! temporary folders: `FIREKEEPER_HOME` points config, library and storage
//! there, and the save folders are temporary too. No test uses the network.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Device {
    home: PathBuf,
}

impl Device {
    fn new(dir: &Path, name: &str) -> Self {
        let home = dir.join(name);
        fs::create_dir_all(&home).unwrap();
        Self { home }
    }

    /// Runs `firekeeper` and returns its output.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_firekeeper"))
            .args(args)
            .env("FIREKEEPER_HOME", &self.home)
            .output()
            .unwrap()
    }

    /// Runs `firekeeper`, expects success and returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "firekeeper {args:?} failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        stdout
    }

    /// Runs `firekeeper`, expects failure and returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "firekeeper {args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// The text after `marker` up to the end of its line.
fn after<'a>(text: &'a str, marker: &str) -> &'a str {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("{marker:?} not in:\n{text}"));
    text[start + marker.len()..].lines().next().unwrap()
}

fn version_id(backup_output: &str) -> String {
    after(backup_output, "Backed up as version ")
        .trim_end_matches('.')
        .to_owned()
}

#[test]
fn a_full_backup_and_restore_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let saves = dir.path().join("saves");
    write(&saves.join("slot1.sav"), "level 1");
    write(&saves.join("profile").join("settings.dat"), "volume 5");
    let saves_arg = saves.to_str().unwrap();

    pc.ok(&["game", "add", "Lantern Keeper"]);
    assert!(pc.ok(&["game", "list"]).contains("Lantern Keeper"));
    pc.ok(&["saves", "set", "lantern keeper", saves_arg]);
    let preview = pc.ok(&["saves", "preview", "Lantern Keeper"]);
    assert!(preview.contains("2 file(s)"), "{preview}");

    // First backup, then nothing to do.
    let v1 = version_id(&pc.ok(&["backup", "Lantern Keeper"]));
    assert!(
        pc.ok(&["backup", "Lantern Keeper"])
            .contains("Nothing to back up")
    );

    // Play: change a slot, add one, remove one.
    write(&saves.join("slot1.sav"), "level 7");
    write(&saves.join("slot2.sav"), "new game");
    fs::remove_file(saves.join("profile").join("settings.dat")).unwrap();
    let dry = pc.ok(&["backup", "Lantern Keeper", "--dry-run"]);
    assert!(dry.contains("1 added, 1 changed, 1 removed"), "{dry}");
    let v2 = version_id(&pc.ok(&["backup", "Lantern Keeper"]));

    let history = pc.ok(&["history", "Lantern Keeper"]);
    let v2_line = history.lines().find(|l| l.starts_with(&v2)).unwrap();
    assert!(
        v2_line.contains("latest") && v2_line.contains("synced here"),
        "{history}"
    );
    assert!(history.lines().any(|l| l.starts_with(&v1)), "{history}");

    // A dry-run restore of v1 changes nothing.
    let plan = pc.ok(&["restore", "Lantern Keeper", &v1, "--dry-run"]);
    assert!(
        plan.contains("overwrite") && plan.contains("remove"),
        "{plan}"
    );
    assert_eq!(read(&saves.join("slot1.sav")), "level 7");

    // Restore v1 for real.
    let restored = pc.ok(&["restore", "Lantern Keeper", &v1]);
    assert_eq!(read(&saves.join("slot1.sav")), "level 1");
    assert_eq!(
        read(&saves.join("profile").join("settings.dat")),
        "volume 5"
    );
    assert!(!saves.join("slot2.sav").exists());
    let recovery = after(&restored, "Undo with `firekeeper undo ")
        .trim_end_matches('`')
        .to_owned();

    // Undo it: back to the v2 files.
    let undo_plan = pc.ok(&["undo", &recovery, "--dry-run"]);
    assert!(undo_plan.contains("put back"), "{undo_plan}");
    assert_eq!(read(&saves.join("slot1.sav")), "level 1");
    pc.ok(&["undo", &recovery]);
    assert_eq!(read(&saves.join("slot1.sav")), "level 7");
    assert_eq!(read(&saves.join("slot2.sav")), "new game");
    assert!(!saves.join("profile").join("settings.dat").exists());

    // Restore the latest version: already matches.
    assert!(
        pc.ok(&["restore", "Lantern Keeper"])
            .contains("Nothing to change")
    );

    // Pin and unpin.
    pc.ok(&["pin", "Lantern Keeper", &v1]);
    let pinned = pc.ok(&["history", "Lantern Keeper"]);
    assert!(
        pinned
            .lines()
            .find(|l| l.starts_with(&v1))
            .unwrap()
            .contains("pinned")
    );
    pc.ok(&["unpin", "Lantern Keeper", &v1]);
    let unpinned = pc.ok(&["history", "Lantern Keeper"]);
    assert!(
        !unpinned
            .lines()
            .find(|l| l.starts_with(&v1))
            .unwrap()
            .contains("pinned")
    );

    // Removing the game leaves its saves alone.
    assert!(
        pc.ok(&["game", "remove", "Lantern Keeper", "--dry-run"])
            .contains("Would remove")
    );
    assert!(pc.ok(&["game", "list"]).contains("Lantern Keeper"));
    pc.ok(&["game", "remove", "Lantern Keeper"]);
    assert!(pc.ok(&["game", "list"]).contains("empty"));
    assert_eq!(read(&saves.join("slot1.sav")), "level 7");
}

#[test]
fn restoring_an_older_version_makes_it_the_next_backup() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let saves = dir.path().join("saves");
    write(&saves.join("slot.sav"), "old");
    pc.ok(&["game", "add", "Game"]);
    pc.ok(&["saves", "set", "Game", saves.to_str().unwrap()]);
    let v1 = version_id(&pc.ok(&["backup", "Game"]));
    write(&saves.join("slot.sav"), "new");
    pc.ok(&["backup", "Game"]);

    let out = pc.ok(&["restore", "Game", &v1]);
    assert!(out.contains("older version"), "{out}");
    let v3 = version_id(&pc.ok(&["backup", "Game"]));
    let history = pc.ok(&["history", "Game"]);
    assert!(
        history.lines().nth(1).unwrap().starts_with(&v3),
        "{history}"
    );
    assert_eq!(history.lines().count(), 4, "{history}");
}

/// Two devices sharing one storage folder and one game ID.
fn two_devices(dir: &Path) -> (Device, Device, PathBuf, PathBuf) {
    let storage = dir.join("shared-storage");
    let a = Device::new(dir, "a");
    let b = Device::new(dir, "b");
    for device in [&a, &b] {
        let config = format!(
            "[storage]\nbackend = \"local\"\npath = {:?}\n",
            storage.to_str().unwrap()
        );
        fs::write(device.home.join("config.toml"), config).unwrap();
    }
    // Each device installs the game in its own folder, so the shared save
    // location is the portable template `<root>/saves`.
    let (root_a, root_b) = (dir.join("root-a"), dir.join("root-b"));
    let (saves_a, saves_b) = (root_a.join("saves"), root_b.join("saves"));
    write(&saves_a.join("slot.sav"), "a1");
    fs::create_dir_all(&saves_b).unwrap();

    let added = a.ok(&["game", "add", "Shared", "--root", root_a.to_str().unwrap()]);
    let id = after(&added, "(").split(')').next().unwrap().to_owned();
    b.ok(&[
        "game",
        "add",
        "Shared",
        "--id",
        &id,
        "--root",
        root_b.to_str().unwrap(),
    ]);
    let set_a = a.ok(&["saves", "set", "Shared", saves_a.to_str().unwrap()]);
    assert!(set_a.contains("<root>/saves"), "{set_a}");
    b.ok(&["saves", "set", "Shared", saves_b.to_str().unwrap()]);
    (a, b, saves_a, saves_b)
}

#[test]
fn a_second_device_restores_then_continues() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, saves_a, saves_b) = two_devices(dir.path());
    a.ok(&["backup", "Shared"]);
    b.ok(&["restore", "Shared"]);
    assert_eq!(read(&saves_b.join("slot.sav")), "a1");

    write(&saves_b.join("slot.sav"), "b2");
    b.ok(&["backup", "Shared"]);
    a.ok(&["restore", "Shared"]);
    assert_eq!(read(&saves_a.join("slot.sav")), "b2");
}

#[test]
fn backing_up_over_a_newer_backup_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, saves_a, saves_b) = two_devices(dir.path());
    a.ok(&["backup", "Shared"]);
    b.ok(&["restore", "Shared"]);

    // Both play without syncing.
    write(&saves_a.join("slot.sav"), "a2");
    a.ok(&["backup", "Shared"]);
    write(&saves_b.join("slot.sav"), "b2");
    let err = b.fails(&["backup", "Shared"]);
    assert!(
        err.contains("newer than what this device last synced"),
        "{err}"
    );
    assert_eq!(b.ok(&["history", "Shared"]).lines().count(), 3);
    assert_eq!(read(&saves_b.join("slot.sav")), "b2");
}

#[test]
fn a_second_device_with_its_own_saves_must_restore_first() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _, saves_b) = two_devices(dir.path());
    a.ok(&["backup", "Shared"]);
    write(&saves_b.join("slot.sav"), "b's own progress");
    let err = b.fails(&["backup", "Shared"]);
    assert!(err.contains("Restore it first"), "{err}");
}

#[test]
fn mistakes_are_refused_without_changes() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let saves = dir.path().join("saves");
    write(&saves.join("a.sav"), "a");

    pc.ok(&["game", "add", "Game"]);
    assert!(
        pc.fails(&["game", "add", "game"])
            .contains("already in the library")
    );
    assert!(pc.fails(&["backup", "Game"]).contains("no save locations"));
    pc.ok(&["saves", "set", "Game", saves.to_str().unwrap()]);
    assert!(
        pc.fails(&["saves", "set", "Game", saves.to_str().unwrap()])
            .contains("--replace")
    );
    pc.ok(&[
        "saves",
        "set",
        "Game",
        saves.to_str().unwrap(),
        "--replace",
        "--exclude",
        "*.bak",
    ]);
    assert!(pc.fails(&["restore", "Game"]).contains("no backups yet"));
    assert!(pc.fails(&["history", "Nope"]).contains("no game matches"));
    assert!(
        pc.fails(&["undo", "nothing-here"])
            .contains("no recovery folder")
    );
    assert!(
        pc.fails(&["game", "add", "X", "--proton", "a", "--wine", "b"])
            .contains("cannot be used with")
    );
}

#[test]
fn dry_runs_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let saves = dir.path().join("saves");
    write(&saves.join("a.sav"), "a");
    pc.ok(&["game", "add", "Game"]);
    pc.ok(&["saves", "set", "Game", saves.to_str().unwrap()]);
    assert!(pc.ok(&["backup", "Game", "--dry-run"]).contains("Dry run"));
    assert!(pc.ok(&["history", "Game"]).contains("no backups yet"));
}

#[test]
fn a_bad_config_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    fs::write(pc.home.join("config.toml"), "[storage]\nbackend = \"s3\"\n").unwrap();
    assert!(pc.fails(&["game", "list"]).contains("config.toml"));
    fs::write(pc.home.join("config.toml"), "[storag]\n").unwrap();
    assert!(pc.fails(&["game", "list"]).contains("config.toml"));
}

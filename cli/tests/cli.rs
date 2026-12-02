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
    // Versions are shown by their short ID, as everywhere else.
    assert!(
        undo_plan.starts_with(&format!("Restore of version {v1} (")),
        "{undo_plan}"
    );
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

/// A game backed up once, with one save file. Returns (device, saves dir,
/// the first version's short ID).
fn backed_up(dir: &Path) -> (Device, PathBuf, String) {
    let pc = Device::new(dir, "pc");
    let saves = dir.join("saves");
    write(&saves.join("slot.sav"), "backed up");
    pc.ok(&["game", "add", "Game"]);
    pc.ok(&["saves", "set", "Game", saves.to_str().unwrap()]);
    let v1 = version_id(&pc.ok(&["backup", "Game"]));
    (pc, saves, v1)
}

#[test]
fn restore_asks_before_replacing_changes_that_were_never_backed_up() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, saves, _) = backed_up(dir.path());
    write(&saves.join("slot.sav"), "played since, not backed up");

    // Not a terminal and no --yes: refused, nothing changed.
    let err = pc.fails(&["restore", "Game"]);
    assert!(err.contains("--yes"), "{err}");
    assert_eq!(read(&saves.join("slot.sav")), "played since, not backed up");

    // The dry run shows what would be lost.
    let dry = pc.ok(&["restore", "Game", "--dry-run"]);
    assert!(dry.contains("changed since your last backup"), "{dry}");
    assert!(dry.contains("slot.sav"), "{dry}");

    // --yes restores, and the lost file is in the recovery folder.
    let out = pc.ok(&["restore", "Game", "--yes"]);
    assert_eq!(read(&saves.join("slot.sav")), "backed up");
    let recovery = after(&out, "Undo with `firekeeper undo ")
        .trim_end_matches('`')
        .to_owned();
    pc.ok(&["undo", &recovery]);
    assert_eq!(read(&saves.join("slot.sav")), "played since, not backed up");
}

#[test]
fn restore_does_not_ask_when_nothing_would_be_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, saves, _) = backed_up(dir.path());
    // A file deleted locally is brought back, not lost.
    fs::remove_file(saves.join("slot.sav")).unwrap();
    let out = pc.ok(&["restore", "Game"]);
    assert!(!out.contains("changed since your last backup"), "{out}");
    assert_eq!(read(&saves.join("slot.sav")), "backed up");
}

/// Restores over a changed file (with --yes) and returns the recovery path.
fn restore_with_recovery(pc: &Device, saves: &Path) -> String {
    write(&saves.join("slot.sav"), "changed");
    let out = pc.ok(&["restore", "Game", "--yes"]);
    after(&out, "Undo with `firekeeper undo ")
        .trim_end_matches('`')
        .to_owned()
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let dest = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &dest);
        } else {
            fs::copy(&path, &dest).unwrap();
        }
    }
}

#[test]
fn undo_refuses_recovery_folders_outside_the_recovery_root() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, saves, _) = backed_up(dir.path());
    let recovery = restore_with_recovery(&pc, &saves);
    let elsewhere = dir.path().join("copied-recovery");
    copy_dir(Path::new(&recovery), &elsewhere);
    let elsewhere = elsewhere.to_str().unwrap();

    let err = pc.fails(&["undo", elsewhere]);
    assert!(err.contains("--force"), "{err}");
    assert_eq!(read(&saves.join("slot.sav")), "backed up");

    let out = pc.run(&["undo", elsewhere, "--force"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("warning"));
    assert_eq!(read(&saves.join("slot.sav")), "changed");
}

#[test]
fn undo_refuses_files_the_save_locations_no_longer_cover() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, saves, _) = backed_up(dir.path());
    let recovery = restore_with_recovery(&pc, &saves);
    let other = dir.path().join("other-saves");
    fs::create_dir_all(&other).unwrap();
    pc.ok(&["saves", "set", "Game", other.to_str().unwrap(), "--replace"]);

    let err = pc.fails(&["undo", &recovery]);
    assert!(err.contains("outside this game's save locations"), "{err}");
    assert_eq!(read(&saves.join("slot.sav")), "backed up");

    pc.ok(&["undo", &recovery, "--force"]);
    assert_eq!(read(&saves.join("slot.sav")), "changed");
}

#[test]
fn leftovers_from_a_killed_restore_are_not_backed_up_and_get_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, saves, _) = backed_up(dir.path());
    let leftover = saves.join(".firekeeper-restore-1-0.tmp");
    write(&leftover, "half-written");

    assert!(
        pc.ok(&["saves", "preview", "Game"])
            .contains("interrupted restore")
    );
    assert!(pc.ok(&["backup", "Game"]).contains("Nothing to back up"));
    let out = pc.ok(&["restore", "Game"]);
    assert!(out.contains("leftover"), "{out}");
    assert!(!leftover.exists());
}

#[test]
fn prune_keeps_the_latest_pinned_and_configured_versions() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    fs::write(
        pc.home.join("config.toml"),
        "[retention]\nkeep_last = 2\nkeep_daily_days = 0\n",
    )
    .unwrap();
    let saves = dir.path().join("saves");
    pc.ok(&["game", "add", "Game"]);
    let mut ids = Vec::new();
    for i in 0..5 {
        write(&saves.join("slot.sav"), &format!("progress {i}"));
        if i == 0 {
            pc.ok(&["saves", "set", "Game", saves.to_str().unwrap()]);
        }
        ids.push(version_id(&pc.ok(&["backup", "Game"])));
    }
    pc.ok(&["pin", "Game", &ids[0]]);

    let dry = pc.ok(&["prune", "--dry-run"]);
    assert!(dry.contains("would delete 2 version(s)"), "{dry}");
    assert_eq!(pc.ok(&["history", "Game"]).lines().count(), 6);

    let done = pc.ok(&["prune", "Game"]);
    assert!(done.contains("deleted 2 version(s)"), "{done}");
    let history = pc.ok(&["history", "Game"]);
    let kept: Vec<&str> = history.lines().skip(1).map(|l| &l[..8]).collect();
    assert_eq!(
        kept,
        [ids[4].as_str(), ids[3].as_str(), ids[0].as_str()],
        "{history}"
    );
    // The kept versions still restore.
    pc.ok(&["restore", "Game", &ids[0]]);
    assert_eq!(read(&saves.join("slot.sav")), "progress 0");
}

#[test]
fn retention_settings_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    fs::write(pc.home.join("config.toml"), "[retention]\nkeep_last = -1\n").unwrap();
    assert!(pc.fails(&["prune"]).contains("config.toml"));
}

#[test]
fn sandbox_cycle_never_writes_to_the_real_folders() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let real = dir.path().join("real");
    write(
        &real.join("Saves").join("slot1").join("save.dat"),
        "level 3",
    );
    write(&real.join("Saves").join("options.ini"), "volume 5");
    // Steam Cloud's own file: copied, but never backed up or counted.
    write(&real.join("Saves").join("steam_autocloud.vdf"), "steam");
    write(&real.join("profile.sav"), "profile");
    let sandbox = dir.path().join("sandbox");
    fs::create_dir_all(&sandbox).unwrap();

    let out = pc.ok(&[
        "dev",
        "sandbox-cycle",
        real.join("Saves").to_str().unwrap(),
        real.join("profile.sav").to_str().unwrap(),
        "--title",
        "Fake Game",
        "--sandbox",
        sandbox.to_str().unwrap(),
    ]);
    assert!(out.contains("All 14 steps passed"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");

    // The originals are untouched, the sandbox is gone, and the user's own
    // home (FIREKEEPER_HOME) was never used.
    assert_eq!(
        read(&real.join("Saves").join("slot1").join("save.dat")),
        "level 3"
    );
    assert_eq!(read(&real.join("profile.sav")), "profile");
    assert!(
        !real
            .join("Saves")
            .join("firekeeper-sandbox-marker.txt")
            .exists()
    );
    assert_eq!(fs::read_dir(&sandbox).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&pc.home).unwrap().count(), 0);
}

#[test]
fn sandbox_cycle_rejects_missing_folders() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let err = pc.fails(&[
        "dev",
        "sandbox-cycle",
        dir.path().join("nope").to_str().unwrap(),
    ]);
    assert!(err.contains("does not exist"), "{err}");
}

/// A device whose manifest cache holds the hand-written fixture manifest,
/// so `saves detect --offline` never downloads anything.
fn device_with_fixture_manifest(dir: &Path) -> Device {
    let pc = Device::new(dir, "pc");
    write(
        &pc.home.join("cache").join("manifest").join("manifest.yaml"),
        include_str!("../../crates/saves/tests/fixtures/manifest.yaml"),
    );
    pc
}

#[test]
fn detect_warns_that_a_similar_name_may_be_another_game() {
    let dir = tempfile::tempdir().unwrap();
    let pc = device_with_fixture_manifest(dir.path());
    pc.ok(&["game", "add", "Ember Qest"]);

    // Not on a terminal and no --pick: nothing is chosen.
    let err = pc.fails(&["saves", "detect", "Ember Qest", "--offline"]);
    assert!(err.contains("--pick N"), "{err}");
    assert!(pc.ok(&["game", "list"]).contains("not set"));

    // An explicit --pick is used, with a reminder to check the preview.
    let out = pc.ok(&["saves", "detect", "Ember Qest", "--offline", "--pick", "1"]);
    assert!(out.contains("may be different games"), "{out}");
    assert!(out.contains("is not an exact match"), "{out}");
    assert!(
        out.contains("Using the manifest entry \"Ember Quest\""),
        "{out}"
    );
}

#[test]
fn detect_uses_an_exact_match_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let pc = device_with_fixture_manifest(dir.path());
    pc.ok(&["game", "add", "Ember Quest"]);
    let out = pc.ok(&["saves", "detect", "Ember Quest", "--offline"]);
    assert!(!out.contains("not an exact match"), "{out}");
    assert!(
        out.contains("Using the manifest entry \"Ember Quest\""),
        "{out}"
    );
}

#[test]
fn preview_lists_files_left_out_by_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let world = dir.path().join("World");
    write(&world.join("level.dat"), "level");
    write(&world.join("level.dat_old"), "old");
    write(&world.join("session.lock"), "lock");
    for i in 0..25 {
        write(&world.join("logs").join(format!("{i:02}.log")), "log");
    }
    pc.ok(&["game", "add", "Blocks"]);
    pc.ok(&[
        "saves",
        "set",
        "Blocks",
        world.to_str().unwrap(),
        "--exclude",
        "session.lock",
        "--exclude",
        "*_old",
        "--exclude",
        "logs/*",
    ]);
    let out = pc.ok(&["saves", "preview", "Blocks"]);
    assert!(out.contains("1 file(s)"), "{out}");
    let excluded = out
        .lines()
        .filter(|l| l.ends_with(": excluded by pattern"))
        .count();
    assert_eq!(excluded, 20, "{out}");
    assert!(out.contains("level.dat_old: excluded by pattern"), "{out}");
    assert!(
        out.contains("… and 7 more file(s) excluded by pattern"),
        "{out}"
    );
}

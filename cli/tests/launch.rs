//! `firekeeper launch` end to end. The "game" is this test binary run again
//! in a helper role: it records the save file it found when it started,
//! then writes a new one. Everything is in temporary folders; the only
//! network use is a loopback port that nothing listens on.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SAVE: &str = "FK_GAME_SAVE";
const SEEN: &str = "FK_GAME_SEEN";
const WRITE: &str = "FK_GAME_WRITE";

/// Not a real test: the body of the fake game. Does nothing in a normal
/// test run.
#[test]
fn game_process() {
    let Ok(save) = std::env::var(SAVE) else {
        return;
    };
    if let Ok(seen) = std::env::var(SEEN) {
        let found = fs::read_to_string(&save).unwrap_or_else(|_| "<none>".to_owned());
        fs::write(seen, found).unwrap();
    }
    if let Ok(text) = std::env::var(WRITE) {
        fs::write(&save, text).unwrap();
    }
    std::process::exit(0);
}

/// The arguments that make this test binary run only `game_process`.
const GAME_ARGS: [&str; 6] = [
    "--",
    "game_process",
    "--exact",
    "--test-threads=1",
    "--nocapture",
    "-q",
];

struct Device {
    home: PathBuf,
    root: PathBuf,
    saves: PathBuf,
    seen: PathBuf,
}

impl Device {
    fn new(dir: &Path, name: &str) -> Self {
        let home = dir.join(name);
        fs::create_dir_all(&home).unwrap();
        // Install folders differ; the save location is `<root>/saves` on both.
        let root = dir.join(format!("{name}-install"));
        let saves = root.join("saves");
        fs::create_dir_all(&saves).unwrap();
        Self {
            home,
            root,
            saves,
            seen: dir.join(format!("{name}-seen.txt")),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_firekeeper"));
        command
            .args(args)
            .env("FIREKEEPER_HOME", &self.home)
            .env("FIREKEEPER_TOKEN_FILE", self.home.join("tokens.json"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        check(self.run(args), args)
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "firekeeper {args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn save_file(&self) -> PathBuf {
        self.saves.join("slot.sav")
    }

    /// Adds the game "Lantern" (with `id` to share another device's) whose
    /// executable is this test binary.
    fn add_game(&self, id: Option<&str>) -> String {
        let exe = std::env::current_exe().unwrap();
        let mut args = vec![
            "game",
            "add",
            "Lantern",
            "--exe",
            exe.to_str().unwrap(),
            "--root",
            self.root.to_str().unwrap(),
        ];
        if let Some(id) = id {
            args.extend(["--id", id]);
        }
        let out = self.ok(&args);
        self.ok(&["saves", "set", "Lantern", self.saves.to_str().unwrap()]);
        out.split('(')
            .nth(1)
            .unwrap()
            .split(')')
            .next()
            .unwrap()
            .to_owned()
    }

    /// `firekeeper launch Lantern [extra]`, where the game writes `text`.
    fn launch(&self, extra: &[&str], text: Option<&str>) -> Output {
        let _ = fs::remove_file(&self.seen);
        let mut args = vec!["launch", "Lantern"];
        args.extend(extra);
        args.extend(GAME_ARGS);
        let mut command = self.command(&args);
        command.env(SAVE, self.save_file()).env(SEEN, &self.seen);
        match text {
            Some(text) => command.env(WRITE, text),
            None => command.env_remove(WRITE),
        };
        command.output().unwrap()
    }

    fn launch_ok(&self, extra: &[&str], text: Option<&str>) -> String {
        check(self.launch(extra, text), &["launch"])
    }

    /// What the game found when it started, or `None` if it never ran.
    fn seen(&self) -> Option<String> {
        fs::read_to_string(&self.seen).ok()
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn check(out: Output, args: &[&str]) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "firekeeper {args:?} failed\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// Two devices sharing one local storage folder.
fn two_devices(dir: &Path) -> (Device, Device) {
    let storage = dir.join("shared-storage");
    let config = format!(
        "[storage]\nbackend = \"local\"\npath = {}\n",
        toml_string(&storage)
    );
    let pc = Device::new(dir, "pc");
    let laptop = Device::new(dir, "laptop");
    fs::write(pc.home.join("config.toml"), &config).unwrap();
    fs::write(laptop.home.join("config.toml"), &config).unwrap();
    let id = pc.add_game(None);
    laptop.add_game(Some(&id));
    (pc, laptop)
}

fn toml_string(path: &Path) -> String {
    format!("{:?}", path.to_str().unwrap())
}

#[test]
fn launch_restores_first_plays_and_backs_up() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, laptop) = two_devices(dir.path());

    // First play anywhere: nothing to restore, a backup afterwards.
    let out = pc.launch_ok(&[], Some("pc 1"));
    assert_eq!(pc.seen().as_deref(), Some("<none>"));
    assert!(out.contains("Saves are up to date"), "{out}");
    assert!(out.contains("Lantern exited (code 0)"), "{out}");
    assert!(out.contains("Backed up as version"), "{out}");

    // The laptop gets the PC's save before the game starts.
    let out = laptop.launch_ok(&[], Some("laptop 2"));
    assert!(out.contains("A newer backup"), "{out}");
    assert_eq!(laptop.seen().as_deref(), Some("pc 1"));
    assert!(out.contains("Backed up as version"), "{out}");

    // And back.
    pc.launch_ok(&[], Some("pc 3"));
    assert_eq!(pc.seen().as_deref(), Some("laptop 2"));

    // A session that changes nothing makes no version.
    let out = pc.launch_ok(&[], None);
    assert_eq!(pc.seen().as_deref(), Some("pc 3"));
    assert!(out.contains("Nothing to back up"), "{out}");
    let history = pc.ok(&["history", "Lantern"]);
    assert_eq!(history.lines().count(), 1 + 3, "{history}");
}

/// The PC's file changed outside Firekeeper while the laptop backed up.
fn conflict(dir: &Path) -> (Device, Device) {
    let (pc, laptop) = two_devices(dir);
    pc.launch_ok(&[], Some("pc 1"));
    laptop.launch_ok(&[], Some("laptop 2"));
    fs::write(pc.save_file(), "pc, played without Firekeeper").unwrap();
    (pc, laptop)
}

#[test]
fn playing_anyway_keeps_both_when_both_sides_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, laptop) = conflict(dir.path());

    // No terminal: playing anyway applies keep both. The laptop's save is
    // played, the PC's own is kept aside, and the save stays pending.
    let out = pc.launch_ok(&[], Some("pc 3 on top of laptop 2"));
    assert!(out.contains("has a pending save"), "{out}");
    assert!(out.contains("playing anyway, which keeps both"), "{out}");
    assert!(out.contains("are kept in"), "{out}");
    assert_eq!(pc.seen().as_deref(), Some("laptop 2"));
    let pending = pc.ok(&["pending"]);
    assert!(pending.contains("kept aside"), "{pending}");

    // Launching again does not ask to keep it twice.
    pc.launch_ok(&[], None);
    assert_eq!(pc.seen().as_deref(), Some("pc 3 on top of laptop 2"));
    assert!(pc.ok(&["pending"]).contains("kept aside"));

    // Overwrite cloud puts the PC's own files back and backs them up.
    let out = pc.ok(&["pending", "resolve", "Lantern", "overwrite-cloud"]);
    assert!(out.contains("Put back"), "{out}");
    assert!(out.contains("Backed up as version"), "{out}");
    assert_eq!(read(&pc.save_file()), "pc, played without Firekeeper");
    assert!(pc.ok(&["pending"]).contains("No pending saves"));
    laptop.launch_ok(&[], None);
    assert_eq!(
        laptop.seen().as_deref(),
        Some("pc, played without Firekeeper")
    );
}

#[test]
fn a_pending_save_can_be_cancelled_or_given_up() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, _laptop) = conflict(dir.path());

    let out = pc.launch(&["--pending", "cancel"], Some("must not run"));
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("the game was not started"), "{err}");
    assert_eq!(pc.seen(), None, "the game ran");
    assert_eq!(read(&pc.save_file()), "pc, played without Firekeeper");

    // Overwrite local: the laptop's save wins; the PC's goes to recovery.
    let out = pc.launch_ok(&["--pending", "overwrite-local"], None);
    assert!(out.contains("Overwrite local"), "{out}");
    assert!(out.contains("firekeeper undo"), "{out}");
    assert_eq!(pc.seen().as_deref(), Some("laptop 2"));
    assert!(pc.ok(&["pending"]).contains("No pending saves"));
}

#[test]
fn outside_changes_without_a_newer_backup_keep_both_by_pinning() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, _laptop) = two_devices(dir.path());
    pc.launch_ok(&[], Some("pc 1"));
    fs::write(pc.save_file(), "edited outside").unwrap();
    let out = pc.launch_ok(&[], None);
    assert!(out.contains("has a pending save"), "{out}");
    assert!(out.contains("Keep both: pinned"), "{out}");
    assert_eq!(pc.seen().as_deref(), Some("edited outside"));
    let history = pc.ok(&["history", "Lantern"]);
    assert!(history.contains("pinned"), "{history}");
    assert_eq!(history.lines().count(), 1 + 2, "{history}");
}

#[test]
fn watch_notices_outside_changes_and_resolve_settles_them() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, _laptop) = two_devices(dir.path());
    pc.launch_ok(&[], Some("pc 1"));
    assert!(!pc.ok(&["watch", "--once"]).contains("Pending save"));

    fs::write(pc.save_file(), "edited outside").unwrap();
    let out = pc.ok(&["watch", "--once"]);
    assert!(out.contains("Pending save: Lantern"), "{out}");
    let list = pc.ok(&["pending"]);
    assert!(list.contains("changed outside Firekeeper"), "{list}");

    let dry = pc.ok(&[
        "pending",
        "resolve",
        "Lantern",
        "overwrite-local",
        "--dry-run",
    ]);
    assert!(dry.contains("Dry run"), "{dry}");
    assert_eq!(read(&pc.save_file()), "edited outside");
    pc.ok(&["pending", "resolve", "Lantern", "overwrite-local"]);
    assert_eq!(read(&pc.save_file()), "pc 1");
    assert!(pc.ok(&["pending"]).contains("No pending saves"));
    let err = pc.fails(&["pending", "resolve", "Lantern", "keep-both"]);
    assert!(err.contains("has no pending save"), "{err}");
}

#[test]
fn a_session_firekeeper_could_not_upload_is_not_pending() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, _laptop) = two_devices(dir.path());
    pc.launch_ok(&[], Some("pc 1"));
    pc.launch_ok(&["--offline"], Some("offline progress"));
    assert!(!pc.ok(&["watch", "--once"]).contains("Pending save"));
    let out = pc.launch_ok(&[], None);
    assert!(!out.contains("pending"), "{out}");
    assert!(out.contains("Backed up as version"), "{out}");
}

#[test]
fn dry_run_starts_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, laptop) = two_devices(dir.path());
    pc.launch_ok(&[], Some("pc 1"));

    let out = laptop.launch_ok(&["--dry-run"], Some("laptop"));
    assert!(out.contains("A newer backup"), "{out}");
    assert!(out.contains("Would start"), "{out}");
    assert!(
        out.contains("Dry run: nothing was changed or started."),
        "{out}"
    );
    assert_eq!(laptop.seen(), None);
    assert!(!laptop.save_file().exists());
}

#[test]
fn offline_launch_skips_the_storage_and_the_next_launch_catches_up() {
    let dir = tempfile::tempdir().unwrap();
    let (pc, laptop) = two_devices(dir.path());
    let out = pc.launch_ok(&["--offline"], Some("offline progress"));
    assert!(out.contains("Playing offline (--offline)"), "{out}");
    assert!(out.contains("were not backed up"), "{out}");
    assert!(!pc.ok(&["history", "Lantern"]).contains("this device"));

    // Online again: the change is uploaded after the next session.
    let out = pc.launch_ok(&[], None);
    assert!(out.contains("never backed up"), "{out}");
    assert!(out.contains("Backed up as version"), "{out}");
    laptop.launch_ok(&[], None);
    assert_eq!(laptop.seen().as_deref(), Some("offline progress"));
}

#[test]
fn an_unreachable_server_means_playing_offline() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    // A loopback port nothing listens on.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = format!("http://127.0.0.1:{port}");
    fs::write(
        pc.home.join("config.toml"),
        format!("[storage]\nbackend = \"server\"\nurl = \"{url}\"\n"),
    )
    .unwrap();
    fs::write(
        pc.home.join("tokens.json"),
        format!("{{\"{url}\": \"not-a-real-token\"}}"),
    )
    .unwrap();
    pc.add_game(None);
    fs::write(pc.save_file(), "before").unwrap();

    let out = pc.launch_ok(&[], Some("played offline"));
    assert!(
        out.contains("Playing offline: the server cannot be reached"),
        "{out}"
    );
    assert_eq!(pc.seen().as_deref(), Some("before"));
    assert!(out.contains("saves stay on this PC"), "{out}");
    assert_eq!(
        fs::read_to_string(pc.save_file()).unwrap(),
        "played offline"
    );
}

#[test]
fn a_game_without_an_executable_is_explained() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    pc.ok(&["game", "add", "Lantern"]);
    let err = pc.fails(&["launch", "Lantern"]);
    assert!(err.contains("has no executable"), "{err}");
    assert!(err.contains("--exe"), "{err}");
}

#[test]
fn a_game_without_save_locations_still_launches() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let exe = std::env::current_exe().unwrap();
    pc.ok(&["game", "add", "Lantern", "--exe", exe.to_str().unwrap()]);
    let out = pc.launch_ok(&[], Some("x"));
    assert!(out.contains("not synced"), "{out}");
    assert_eq!(pc.seen().as_deref(), Some("<none>"));
}

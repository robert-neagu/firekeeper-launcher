//! Emulated games from the CLI. `HOME` and the XDG folders point into a
//! temporary folder, so no real emulator folder is ever read. Unix only:
//! on Windows the user folders cannot be redirected for a test; the
//! profile logic itself is tested on both in `firekeeper-emulators`.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_firekeeper"))
            .args(args)
            .env("FIREKEEPER_HOME", self.root.join("fk"))
            .env("FIREKEEPER_TOKEN_FILE", self.root.join("tokens.json"))
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("XDG_DATA_HOME", self.home().join(".local/share"))
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{args:?}\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "{args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

fn touch(base: &Path, files: &[&str]) {
    for file in files {
        let path = base.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, file.as_bytes()).unwrap();
    }
}

#[test]
fn an_emulated_game_syncs_only_its_own_memory_cards() {
    let pc = Pc::new();
    let duck = pc.home().join(".local/share/duckstation");
    touch(
        &duck,
        &[
            "memcards/SLUS-00594_1.mcd",
            "memcards/SLUS-00067_1.mcd",
            "savestates/SLUS-00594_1.sav",
        ],
    );

    assert!(pc.ok(&["emulators"]).contains("duckstation"));
    pc.ok(&[
        "game",
        "add",
        "Lantern Racer",
        "--emulator",
        "duckstation",
        "--game-key",
        "SLUS-00594",
    ]);
    let out = pc.ok(&["saves", "detect", "Lantern Racer"]);
    assert!(out.contains("DuckStation profile"), "{out}");
    let preview = pc.ok(&["saves", "preview", "Lantern Racer"]);
    assert!(preview.contains("SLUS-00594_1.mcd"), "{preview}");
    assert!(!preview.contains("SLUS-00067"), "{preview}");
    assert!(!preview.contains("savestates"), "{preview}");

    // Save states only when asked.
    let out = pc.ok(&[
        "saves",
        "detect",
        "Lantern Racer",
        "--replace",
        "--with-states",
    ]);
    assert!(out.contains("Save states are included"), "{out}");
    assert!(
        pc.ok(&["saves", "preview", "Lantern Racer"])
            .contains("SLUS-00594_1.sav")
    );

    assert!(
        pc.ok(&["backup", "Lantern Racer"])
            .contains("Backed up as version")
    );
    assert!(pc.ok(&["game", "list"]).contains("emulator"));
}

#[test]
fn shared_memory_cards_point_to_the_whole_folder() {
    let pc = Pc::new();
    touch(
        &pc.home().join(".config/PCSX2"),
        &["memcards/Mcd001.ps2", "memcards/Mcd002.ps2"],
    );
    pc.ok(&[
        "game",
        "add",
        "Lantern Rally",
        "--emulator",
        "pcsx2",
        "--game-key",
        "SLUS-20946",
    ]);
    let out = pc.ok(&["saves", "detect", "Lantern Rally"]);
    assert!(out.contains("--whole-folder"), "{out}");
    let out = pc.ok(&[
        "saves",
        "detect",
        "Lantern Rally",
        "--replace",
        "--whole-folder",
    ]);
    assert!(out.contains("shared by all its games"), "{out}");
    let preview = pc.ok(&["saves", "preview", "Lantern Rally"]);
    assert!(
        preview.contains("Mcd001.ps2") && preview.contains("Mcd002.ps2"),
        "{preview}"
    );
}

#[test]
fn a_portable_emulator_is_found_through_root() {
    let pc = Pc::new();
    let portable = pc.root.join("Ryujinx-portable");
    touch(
        &portable.join("portable"),
        &["bis/user/save/0000000000000003/0/save.dat"],
    );
    pc.ok(&[
        "game",
        "add",
        "Lantern Odyssey",
        "--emulator",
        "ryujinx",
        "--game-key",
        "0000000000000003",
        "--root",
        portable.to_str().unwrap(),
    ]);
    pc.ok(&["saves", "detect", "Lantern Odyssey"]);
    assert!(
        pc.ok(&["saves", "preview", "Lantern Odyssey"])
            .contains("save.dat")
    );
}

#[test]
fn bad_keys_unknown_emulators_and_missing_folders_are_explained() {
    let pc = Pc::new();
    let err = pc.fails(&[
        "game",
        "add",
        "X",
        "--emulator",
        "ryujinx",
        "--game-key",
        "3",
    ]);
    assert!(err.contains("16-digit"), "{err}");
    let err = pc.fails(&["game", "add", "X", "--emulator", "mame", "--game-key", "x"]);
    assert!(err.contains("saves set"), "{err}");
    let err = pc.fails(&["game", "add", "X", "--emulator", "dolphin"]);
    assert!(err.contains("--game-key"), "{err}");

    pc.ok(&[
        "game",
        "add",
        "Y",
        "--emulator",
        "ppsspp",
        "--game-key",
        "ULUS10041",
    ]);
    let err = pc.fails(&["saves", "detect", "Y"]);
    assert!(err.contains("data folder was not found"), "{err}");
    assert!(err.contains("--root"), "{err}");
    // Not for native games.
    pc.ok(&["game", "add", "Z"]);
    let err = pc.fails(&["saves", "detect", "Z", "--with-states", "--offline"]);
    assert!(err.contains("emulated games"), "{err}");
}

//! Every built-in profile finds exactly one game's saves in a made-up
//! emulator folder holding two games, plus save states only when asked,
//! and the whole folder as the fallback. Nothing outside a temp folder is
//! read.

#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use firekeeper_core::{Game, GameId, GameKind, Install, PathContext, SaveLocator, Timestamp};
use firekeeper_emulators::{EmulatorLocator, ProfileError, Profiles, SpecOptions};
use firekeeper_saves::snapshot::{ScanOptions, scan};

struct Home {
    _dir: tempfile::TempDir,
    home: PathBuf,
    ctx: PathContext,
}

/// A fake Linux home with the usual XDG folders.
fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let ctx = PathContext::new()
        .with("home", &home)
        .with("xdgConfig", home.join(".config"))
        .with("xdgData", home.join(".local/share"));
    Home {
        _dir: dir,
        home,
        ctx,
    }
}

fn touch(base: &Path, files: &[&str]) {
    for file in files {
        let path = base.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, file.as_bytes()).unwrap();
    }
}

/// The files `id`'s spec finds for `key`, relative to `base`, with `/`.
fn found(h: &Home, id: &str, key: &str, options: SpecOptions, base: &Path) -> BTreeSet<String> {
    let profiles = Profiles::builtin().unwrap();
    let profile = profiles.get(id).unwrap();
    let roots = profile.existing_roots(&h.ctx);
    assert_eq!(roots.len(), 1, "{id}: roots found {roots:?}");
    let spec = profile.spec(key, &roots, options).unwrap();
    let report = scan(&spec, &h.ctx, &ScanOptions::default()).unwrap();
    report
        .disk_paths
        .iter()
        .map(|p| {
            p.strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

const SAVES: SpecOptions = SpecOptions {
    states: false,
    whole_folder: false,
};
const WITH_STATES: SpecOptions = SpecOptions {
    states: true,
    whole_folder: false,
};
const WHOLE: SpecOptions = SpecOptions {
    states: false,
    whole_folder: true,
};

#[test]
fn retroarch_matches_the_rom_name_in_both_layouts() {
    let h = home();
    let base = h.home.join(".config/retroarch");
    touch(
        &base,
        &[
            "saves/Lantern Quest [!] (USA).srm",
            "saves/Lantern Quest [!] (USA).rtc",
            "saves/Snes9x/Lantern Quest [!] (USA).srm",
            "saves/Lantern Quest 2 (USA).srm",
            "saves/Lantern Quest [!] (USA) Beta.srm",
            "states/Lantern Quest [!] (USA).state",
            "states/Lantern Quest [!] (USA).state1",
            "states/Lantern Quest 2 (USA).state",
        ],
    );
    let key = "Lantern Quest [!] (USA).sfc";
    assert_eq!(
        found(&h, "retroarch", key, SAVES, &base),
        set(&[
            "saves/Lantern Quest [!] (USA).rtc",
            "saves/Lantern Quest [!] (USA).srm",
            "saves/Snes9x/Lantern Quest [!] (USA).srm",
        ])
    );
    let with_states = found(&h, "retroarch", key, WITH_STATES, &base);
    assert!(with_states.contains("states/Lantern Quest [!] (USA).state1"));
    assert!(!with_states.contains("states/Lantern Quest 2 (USA).state"));
    assert_eq!(found(&h, "retroarch", key, WHOLE, &base).len(), 5);
}

#[test]
fn dolphin_finds_wii_titles_and_gci_files_by_game_id() {
    let h = home();
    let base = h.home.join(".local/share/dolphin-emu");
    touch(
        &base,
        &[
            // Wii: game ID RMGE01 → title folder 524d4745.
            "Wii/title/00010000/524d4745/data/banner.bin",
            "Wii/title/00010000/524d4745/data/save.bin",
            "Wii/title/00010000/53423445/data/other.bin",
            // GameCube GCI folders, two regions and slots.
            "GC/USA/Card A/01-GLNE-lantern_save.gci",
            "GC/EUR/Card B/01-GLNE-lantern_extra.gci",
            "GC/USA/Card A/8P-GOTH-other.gci",
            "StateSaves/GLNE01.s01",
            "StateSaves/GOTH8P.s01",
        ],
    );
    assert_eq!(
        found(&h, "dolphin", "RMGE01", SAVES, &base),
        set(&[
            "Wii/title/00010000/524d4745/data/banner.bin",
            "Wii/title/00010000/524d4745/data/save.bin",
        ])
    );
    assert_eq!(
        found(&h, "dolphin", "GLNE01", WITH_STATES, &base),
        set(&[
            "GC/EUR/Card B/01-GLNE-lantern_extra.gci",
            "GC/USA/Card A/01-GLNE-lantern_save.gci",
            "StateSaves/GLNE01.s01",
        ])
    );
}

#[test]
fn pcsx2_finds_folder_memory_card_saves_by_serial() {
    let h = home();
    let base = h.home.join(".config/PCSX2");
    touch(
        &base,
        &[
            "memcards/Mcd001.ps2/BASLUS-20946LQ/icon.sys",
            "memcards/Mcd001.ps2/BASLUS-20946LQ/data",
            "memcards/Mcd001.ps2/BESLES-50366/data",
            "memcards/Mcd002.ps2/BASLUS-20946LQ2/data",
            "sstates/SLUS-20946 (ABCD1234).01.p2s",
            "sstates/SLES-50366 (FFFF0000).01.p2s",
        ],
    );
    assert_eq!(
        found(&h, "pcsx2", "SLUS-20946", SAVES, &base),
        set(&[
            "memcards/Mcd001.ps2/BASLUS-20946LQ/data",
            "memcards/Mcd001.ps2/BASLUS-20946LQ/icon.sys",
            "memcards/Mcd002.ps2/BASLUS-20946LQ2/data",
        ])
    );
    assert!(
        found(&h, "pcsx2", "SLUS-20946", WITH_STATES, &base)
            .contains("sstates/SLUS-20946 (ABCD1234).01.p2s")
    );
}

#[test]
fn pcsx2_file_memory_cards_find_nothing_per_game_but_the_fallback_works() {
    let h = home();
    let base = h.home.join(".config/PCSX2");
    touch(&base, &["memcards/Mcd001.ps2", "memcards/Mcd002.ps2"]);
    assert!(found(&h, "pcsx2", "SLUS-20946", SAVES, &base).is_empty());
    assert_eq!(
        found(&h, "pcsx2", "SLUS-20946", WHOLE, &base),
        set(&["memcards/Mcd001.ps2", "memcards/Mcd002.ps2"])
    );
}

#[test]
fn ppsspp_finds_savedata_folders_by_game_id() {
    let h = home();
    let base = h.home.join(".config/ppsspp/PSP");
    touch(
        &base,
        &[
            "SAVEDATA/ULUS10041DATA00/PARAM.SFO",
            "SAVEDATA/ULUS10041DATA01/PARAM.SFO",
            "SAVEDATA/ULUS10042DATA00/PARAM.SFO",
            "PPSSPP_STATE/ULUS10041_1.00_0.ppst",
        ],
    );
    assert_eq!(
        found(&h, "ppsspp", "ULUS10041", SAVES, &base),
        set(&[
            "SAVEDATA/ULUS10041DATA00/PARAM.SFO",
            "SAVEDATA/ULUS10041DATA01/PARAM.SFO",
        ])
    );
    assert_eq!(
        found(&h, "ppsspp", "ULUS10041", WITH_STATES, &base).len(),
        3
    );
}

#[test]
fn duckstation_finds_the_game_s_memory_cards() {
    let h = home();
    let base = h.home.join(".local/share/duckstation");
    touch(
        &base,
        &[
            "memcards/SLUS-00594_1.mcd",
            "memcards/SLUS-00594_2.mcd",
            "memcards/SLUS-00067_1.mcd",
            "savestates/SLUS-00594_1.sav",
        ],
    );
    assert_eq!(
        found(&h, "duckstation", "SLUS-00594", SAVES, &base),
        set(&["memcards/SLUS-00594_1.mcd", "memcards/SLUS-00594_2.mcd"])
    );
    assert_eq!(
        found(&h, "duckstation", "SLUS-00594", WITH_STATES, &base).len(),
        3
    );
}

#[test]
fn ryujinx_finds_the_numbered_save_folder() {
    let h = home();
    // The Ryubing Flatpak.
    let base = h
        .home
        .join(".var/app/io.github.ryubing.Ryujinx/config/Ryujinx");
    touch(
        &base,
        &[
            "bis/user/save/0000000000000003/0/save.dat",
            "bis/user/save/0000000000000003/1/save.dat",
            "bis/user/save/0000000000000004/0/other.dat",
        ],
    );
    assert_eq!(
        found(&h, "ryujinx", "0000000000000003", SAVES, &base),
        set(&[
            "bis/user/save/0000000000000003/0/save.dat",
            "bis/user/save/0000000000000003/1/save.dat",
        ])
    );
    // No save states for Switch: asking for them changes nothing.
    assert_eq!(
        found(&h, "ryujinx", "0000000000000003", WITH_STATES, &base).len(),
        2
    );
}

#[test]
fn keys_are_checked() {
    let profiles = Profiles::builtin().unwrap();
    let ryujinx = profiles.get("ryujinx").unwrap();
    assert!(matches!(
        ryujinx.check_key("3"),
        Err(ProfileError::BadKey { .. })
    ));
    let retroarch = profiles.get("retroarch").unwrap();
    for bad in ["", "../x.sfc", "a/b.sfc", "a\\b.sfc", " x.sfc"] {
        assert!(retroarch.check_key(bad).is_err(), "{bad:?}");
    }
    assert!(matches!(
        profiles.get("mame"),
        Err(ProfileError::Unknown(_))
    ));
}

#[test]
fn a_profile_folder_adds_and_replaces_profiles() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("cemu.toml"),
        r#"
id = "cemu"
name = "Cemu"
roots = ["<xdgData>/Cemu"]
[key]
kind = "title_id"
description = "the title ID"
example = "0005000010101c00"
[saves]
paths = ["mlc01/usr/save/{key|first4}/{key}"]
[fallback]
paths = ["mlc01/usr/save"]
"#,
    )
    .unwrap();
    let mut profiles = Profiles::builtin().unwrap();
    let before = profiles.all().len();
    profiles.load_dir(dir.path()).unwrap();
    assert_eq!(profiles.all().len(), before + 1);
    assert!(profiles.get("cemu").is_ok());

    fs::write(dir.path().join("bad.toml"), "id = \"Bad Id\"").unwrap();
    assert!(profiles.load_dir(dir.path()).is_err());
}

#[test]
fn invalid_profiles_are_refused() {
    let mut profiles = Profiles::builtin().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let base = r#"
id = "x"
name = "X"
roots = ["<home>/x"]
[key]
kind = "k"
description = "d"
example = "e"
[fallback]
paths = ["saves"]
"#;
    for saves in [
        "[saves]\npaths = [\"../escape/{key}\"]",
        "[saves]\npaths = [\"/abs/{key}\"]",
        "[saves]\npaths = [\"s/{name}\"]",
        "[saves]\npaths = [\"s/{key|reverse}\"]",
    ] {
        fs::write(dir.path().join("x.toml"), format!("{base}{saves}")).unwrap();
        assert!(profiles.load_dir(dir.path()).is_err(), "{saves}");
    }
}

#[test]
fn the_locator_detects_emulated_games_only() {
    let locator = EmulatorLocator::new(Profiles::builtin().unwrap());
    let game = |kind| Game {
        id: GameId::generate(),
        title: "Lantern".into(),
        kind,
        save_spec: None,
        cover: None,
        created_at: Timestamp::now(),
    };
    let install = |game: &Game| Install {
        game: game.id,
        device: firekeeper_core::DeviceId::generate(),
        root: PathBuf::from("install"),
        launch: firekeeper_core::LaunchSpec {
            executable: PathBuf::from("emulator"),
            args: Vec::new(),
            env: Default::default(),
            working_dir: None,
            runner: firekeeper_core::RunnerConfig::Native,
        },
        rom: None,
        version: None,
    };
    let emulated = game(GameKind::Emulated {
        emulator: "duckstation".into(),
        game_key: "SLUS-00594".into(),
    });
    let spec = locator.detect(&emulated, &install(&emulated)).unwrap();
    assert!(
        spec.paths
            .iter()
            .any(|p| p.as_str() == "<xdgData>/duckstation/memcards/SLUS-00594_*.mcd")
    );
    let native = game(GameKind::Native);
    assert!(locator.detect(&native, &install(&native)).is_none());
}

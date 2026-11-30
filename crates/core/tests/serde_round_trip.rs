//! Every core type survives a JSON round trip unchanged.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;

use firekeeper_core::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T) {
    let json = serde_json::to_string_pretty(value).unwrap();
    let back: T = serde_json::from_str(&json).unwrap();
    assert_eq!(
        &back, value,
        "round trip changed the value; JSON was:\n{json}"
    );
}

fn sample_hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}

fn sample_spec() -> SaveSpec {
    SaveSpec {
        source: SaveSource::EmulatorProfile {
            profile: "dolphin".into(),
            game_key: "GALE01".into(),
        },
        paths: vec![PathTemplate::new("<winDocuments>/Game/Saves")],
        include: vec![Glob::new("*.sav")],
        exclude: vec![Glob::new("*.bak")],
        registry: vec![RegistryKey::new("HKEY_CURRENT_USER/Software/Game")],
    }
}

#[test]
fn game_round_trips_for_every_kind() {
    let kinds = [
        GameKind::Native,
        GameKind::Emulated {
            emulator: "retroarch".into(),
            game_key: "game.sfc".into(),
        },
        GameKind::CatalogApp {
            entry: "zelda64recomp".into(),
        },
    ];
    for kind in kinds {
        round_trip(&Game {
            id: GameId::generate(),
            title: "A Game".into(),
            kind,
            save_spec: Some(sample_spec()),
            cover: Some(ArtworkRef(sample_hash(7))),
            created_at: Timestamp::now(),
        });
    }
}

#[test]
fn install_round_trips_for_every_runner() {
    let runners = [
        RunnerConfig::Native,
        RunnerConfig::Proton {
            proton: PathBuf::from("/opt/proton"),
            prefix: PathBuf::from("/games/prefix"),
        },
        RunnerConfig::Wine {
            wine: None,
            prefix: PathBuf::from("/games/wine"),
        },
    ];
    for runner in runners {
        round_trip(&Install {
            game: GameId::generate(),
            device: DeviceId::generate(),
            root: PathBuf::from("/games/a-game"),
            launch: LaunchSpec {
                executable: PathBuf::from("/games/a-game/game.exe"),
                args: vec!["--windowed".into()],
                env: BTreeMap::from([("DXVK_HUD".into(), "fps".into())]),
                working_dir: None,
                runner,
            },
            rom: Some(PathBuf::from("/roms/game.sfc")),
            version: Some("v1.2.0".into()),
        });
    }
}

#[test]
fn save_spec_round_trips_for_every_source() {
    let sources = [
        SaveSource::Manifest {
            name: "Celeste".into(),
        },
        SaveSource::Manual,
        sample_spec().source,
    ];
    for source in sources {
        round_trip(&SaveSpec {
            source,
            ..sample_spec()
        });
    }
}

#[test]
fn save_version_round_trips() {
    let file = FileEntry {
        root: PathTemplate::new("<xdgData>/Game"),
        path: RelPath::new("slot1/save.dat").unwrap(),
        size: 2048,
        hash: sample_hash(1),
        mtime: Timestamp::now(),
    };
    round_trip(&SaveVersion {
        id: VersionId::generate(),
        game: GameId::generate(),
        device: DeviceId::generate(),
        parent: Some(VersionId::generate()),
        manifest: vec![file],
        size: 2048,
        created_at: Timestamp::now(),
        pinned: true,
    });
}

#[test]
fn device_round_trips() {
    round_trip(&Device {
        id: DeviceId::generate(),
        name: "Steam Deck".into(),
        os: Os::Linux,
        paired_at: Timestamp::now(),
    });
}

#[test]
fn catalog_entry_round_trips() {
    round_trip(&CatalogEntry {
        id: "example".into(),
        title: "Example".into(),
        kind: EntryKind::Port,
        repo: RepoRef {
            host: RepoHost::Gitlab,
            owner: "someone".into(),
            name: "example".into(),
        },
        assets: AssetRules::from([(
            Platform::new("linux-x86_64"),
            AssetRule {
                pattern: Glob::new("*linux*.tar.gz"),
                exec: RelPath::new("bin/example").unwrap(),
            },
        )]),
        requires_user_files: vec![],
        saves: vec![PathTemplate::new("<root>/saves")],
        tags: vec!["port".into()],
        homepage: None,
    });
}

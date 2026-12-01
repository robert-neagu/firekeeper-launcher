//! Manual save specs: from picked folders to templates and back.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use firekeeper_core::{
    DeviceDirs, Glob, Os, PathContext, PathTemplate, RunnerConfig, SaveLocator, SaveSource,
    TemplateError,
};
use firekeeper_saves::manual::{ManualError, ManualLocator, spec_from_selection};

/// A Linux-style device whose home is `home`.
fn dirs(home: &Path) -> DeviceDirs {
    DeviceDirs {
        os: Os::Linux,
        home: home.to_path_buf(),
        user_name: "deck".into(),
        xdg_data: Some(home.join(".local").join("share")),
        xdg_config: Some(home.join(".config")),
        win_app_data: None,
        win_local_app_data: None,
        win_local_app_data_low: None,
        win_documents: None,
        win_public: None,
        win_program_data: None,
        win_dir: None,
    }
}

fn templates(spec: &firekeeper_core::SaveSpec) -> Vec<&str> {
    spec.paths.iter().map(PathTemplate::as_str).collect()
}

#[test]
fn picked_folders_become_portable_templates() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("Games").join("lantern");
    let ctx = PathContext::for_game(&dirs(home.path()), Some(&root), &RunnerConfig::Native);
    let picked = vec![
        home.path().join(".local").join("share").join("Lantern"),
        root.join("saves"),
        home.path().join(".lantern.cfg"),
    ];
    let spec = spec_from_selection(&picked, &[], &[], &ctx).unwrap();
    assert_eq!(spec.source, SaveSource::Manual);
    assert_eq!(
        templates(&spec),
        ["<xdgData>/Lantern", "<root>/saves", "<home>/.lantern.cfg"]
    );

    // The same spec resolves back to the picked paths.
    let resolved = ManualLocator::new().resolve(&spec, &ctx).unwrap();
    assert_eq!(resolved, picked);
}

#[test]
fn a_spec_made_on_one_device_resolves_on_another() {
    let deck = tempfile::tempdir().unwrap();
    let desktop = tempfile::tempdir().unwrap();
    let on_deck = PathContext::for_game(&dirs(deck.path()), None, &RunnerConfig::Native);
    let picked = vec![deck.path().join(".config").join("lantern")];
    let spec = spec_from_selection(&picked, &[], &[], &on_deck).unwrap();

    let on_desktop = PathContext::for_game(&dirs(desktop.path()), None, &RunnerConfig::Native);
    let resolved = ManualLocator::new().resolve(&spec, &on_desktop).unwrap();
    assert_eq!(resolved, [desktop.path().join(".config").join("lantern")]);
}

#[test]
fn windows_paths_picked_in_a_proton_prefix_resolve_in_another_prefix() {
    let home = tempfile::tempdir().unwrap();
    let proton = |id: &str| RunnerConfig::Proton {
        proton: PathBuf::from("proton"),
        prefix: home.path().join("compatdata").join(id),
    };
    let first = PathContext::for_game(&dirs(home.path()), None, &proton("1"));
    let docs = |id: &str| {
        home.path()
            .join("compatdata")
            .join(id)
            .join("pfx")
            .join("drive_c")
            .join("users")
            .join("steamuser")
            .join("Documents")
    };
    let picked = vec![docs("1").join("Lantern")];
    let spec = spec_from_selection(&picked, &[], &[], &first).unwrap();
    assert_eq!(templates(&spec), ["<winDocuments>/Lantern"]);

    let second = PathContext::for_game(&dirs(home.path()), None, &proton("2"));
    let resolved = ManualLocator::new().resolve(&spec, &second).unwrap();
    assert_eq!(resolved, [docs("2").join("Lantern")]);
}

#[test]
fn nested_and_duplicate_picks_are_dropped() {
    let home = tempfile::tempdir().unwrap();
    let ctx = PathContext::for_game(&dirs(home.path()), None, &RunnerConfig::Native);
    let saves = home.path().join("saves");
    let picked = vec![
        saves.join("slot1"),
        saves.clone(),
        saves.join("slot2").join("a.sav"),
        saves.clone(),
        home.path().join("saves-backup"),
    ];
    let spec = spec_from_selection(&picked, &[], &[], &ctx).unwrap();
    // `saves-backup` is a sibling, not inside `saves`, so it stays.
    assert_eq!(templates(&spec), ["<home>/saves", "<home>/saves-backup"]);
}

#[test]
fn include_and_exclude_patterns_are_kept_and_checked() {
    let home = tempfile::tempdir().unwrap();
    let ctx = PathContext::for_game(&dirs(home.path()), None, &RunnerConfig::Native);
    let picked = vec![home.path().join("saves")];
    let include = vec![Glob::new("*.sav")];
    let exclude = vec![Glob::new("autosave*")];
    let spec = spec_from_selection(&picked, &include, &exclude, &ctx).unwrap();
    assert_eq!(spec.include, include);
    assert_eq!(spec.exclude, exclude);

    let bad = spec_from_selection(&picked, &[Glob::new("../*")], &[], &ctx);
    assert!(matches!(bad, Err(ManualError::Pattern(_))));
}

#[test]
fn glob_characters_in_names_are_escaped() {
    let home = tempfile::tempdir().unwrap();
    let ctx = PathContext::for_game(&dirs(home.path()), None, &RunnerConfig::Native);
    let picked = vec![home.path().join("Saves [old]")];
    let spec = spec_from_selection(&picked, &[], &[], &ctx).unwrap();
    assert_eq!(templates(&spec), ["<home>/Saves [[]old[]]"]);
}

#[test]
fn templates_with_globs_resolve_with_the_glob_kept() {
    let home = tempfile::tempdir().unwrap();
    let ctx = PathContext::for_game(&dirs(home.path()), None, &RunnerConfig::Native);
    let spec = firekeeper_core::SaveSpec {
        source: SaveSource::Manual,
        paths: vec![PathTemplate::new("<home>/saves/*/slot?.sav")],
        include: vec![],
        exclude: vec![],
        registry: vec![],
    };
    let resolved = ManualLocator::new().resolve(&spec, &ctx).unwrap();
    assert_eq!(
        resolved,
        [home.path().join("saves").join("*").join("slot?.sav")]
    );
}

#[test]
fn empty_and_relative_selections_are_rejected() {
    let home = tempfile::tempdir().unwrap();
    let ctx = PathContext::for_game(&dirs(home.path()), None, &RunnerConfig::Native);
    assert_eq!(
        spec_from_selection(&[], &[], &[], &ctx),
        Err(ManualError::NothingSelected)
    );
    let relative = spec_from_selection(&[PathBuf::from("saves")], &[], &[], &ctx);
    assert!(matches!(
        relative,
        Err(ManualError::Template(TemplateError::NotAbsolute(_)))
    ));
}

#[test]
fn the_manual_locator_never_detects_on_its_own() {
    use firekeeper_core::{DeviceId, Game, GameId, GameKind, Install, LaunchSpec, Timestamp};
    let game = Game {
        id: GameId::generate(),
        title: "Anything".into(),
        kind: GameKind::Native,
        save_spec: None,
        cover: None,
        created_at: Timestamp::now(),
    };
    let install = Install {
        game: game.id,
        device: DeviceId::generate(),
        root: PathBuf::from("root"),
        launch: LaunchSpec {
            executable: PathBuf::from("game"),
            args: vec![],
            env: Default::default(),
            working_dir: None,
            runner: RunnerConfig::Native,
        },
        rom: None,
        version: None,
    };
    assert!(ManualLocator::new().detect(&game, &install).is_none());
}

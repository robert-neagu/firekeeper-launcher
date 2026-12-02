//! Shortcuts written into made-up Steam folders in temp directories. No
//! real Steam file is read or written.

#![allow(clippy::unwrap_used, missing_docs)]

use std::fs;
use std::path::{Path, PathBuf};

use firekeeper_steam::vdf::{self, Value};
use firekeeper_steam::{Artwork, ShortcutRequest, appid, apply, find_installs, plan, users};

/// A shortcut someone added by hand, with fields Firekeeper does not
/// write (a tag, a different type), which must survive untouched.
fn existing_shortcut() -> Value {
    Value::Map(vec![
        ("appid".into(), Value::Int(-1_234_567)),
        ("AppName".into(), Value::Str("Other Game".into())),
        ("Exe".into(), Value::Str("\"/opt/other/run.sh\"".into())),
        ("StartDir".into(), Value::Str("\"/opt/other\"".into())),
        ("LaunchOptions".into(), Value::Str("--fullscreen".into())),
        ("LastPlayTime".into(), Value::Int(1_700_000_000)),
        (
            "tags".into(),
            Value::Map(vec![("0".into(), Value::Str("favorite".into()))]),
        ),
        ("SomethingNew".into(), Value::U64(42)),
    ])
}

fn user_config(dir: &Path) -> PathBuf {
    let config = dir.join("Steam/userdata/12345678/config");
    fs::create_dir_all(&config).unwrap();
    config
}

fn request(art: Artwork) -> ShortcutRequest {
    ShortcutRequest {
        title: "Lantern Keeper".into(),
        program: PathBuf::from("/home/deck/bin/firekeeper"),
        args: vec![
            "launch".into(),
            "01a23243-797e-7141-b19e-f2bd61892fda".into(),
        ],
        match_key: "01a23243-797e-7141-b19e-f2bd61892fda".into(),
        flatpak: false,
        artwork: art,
    }
}

fn shortcuts(entries: &[(String, Value)]) -> &Vec<(String, Value)> {
    entries
        .iter()
        .find(|(k, _)| k == "shortcuts")
        .unwrap()
        .1
        .as_map()
        .unwrap()
}

fn get<'a>(fields: &'a Value, name: &str) -> &'a Value {
    &fields
        .as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k == name)
        .unwrap()
        .1
}

#[test]
fn a_new_shortcut_is_added_and_the_others_are_kept_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let config = user_config(dir.path());
    let original = vdf::write(&[(
        "shortcuts".into(),
        Value::Map(vec![("0".into(), existing_shortcut())]),
    )]);
    fs::write(config.join("shortcuts.vdf"), &original).unwrap();

    let plan = plan(&config, &request(Artwork::default())).unwrap();
    assert_eq!(plan.updates, None);
    assert_eq!(plan.exe, "\"/home/deck/bin/firekeeper\"");
    assert_eq!(
        plan.launch_options,
        "launch 01a23243-797e-7141-b19e-f2bd61892fda"
    );
    assert_eq!(plan.appid, appid(&plan.exe, "Lantern Keeper"));
    assert!(plan.appid >= 0x8000_0000);
    // Planning writes nothing.
    assert_eq!(fs::read(config.join("shortcuts.vdf")).unwrap(), original);

    let applied = apply(&plan, "20261202T120000").unwrap();
    let backup = applied.backup.unwrap();
    assert_eq!(fs::read(&backup).unwrap(), original);

    let written = fs::read(config.join("shortcuts.vdf")).unwrap();
    // The old shortcut's bytes are unchanged at the start of the file.
    let old_body = &original[..original.len() - 2];
    assert_eq!(&written[..old_body.len()], old_body);
    let entries = vdf::parse(&written).unwrap();
    let list = shortcuts(&entries);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].1, existing_shortcut());
    assert_eq!(list[1].0, "1");
    let new = &list[1].1;
    assert_eq!(get(new, "AppName"), &Value::Str("Lantern Keeper".into()));
    assert_eq!(
        get(new, "appid"),
        &Value::Int(i32::from_le_bytes(plan.appid.to_le_bytes()))
    );
    assert_eq!(
        get(new, "StartDir"),
        &Value::Str("\"/home/deck/bin\"".into())
    );
}

#[test]
fn adding_the_same_game_again_updates_its_shortcut() {
    let dir = tempfile::tempdir().unwrap();
    let config = user_config(dir.path());
    let first = plan(&config, &request(Artwork::default())).unwrap();
    assert!(apply(&first, "1").unwrap().backup.is_none());

    let mut again = request(Artwork::default());
    again.title = "Lantern Keeper (renamed)".into();
    let second = plan(&config, &again).unwrap();
    assert_eq!(second.updates.as_deref(), Some("0"));
    apply(&second, "2").unwrap();
    let entries = vdf::parse(&fs::read(config.join("shortcuts.vdf")).unwrap()).unwrap();
    let list = shortcuts(&entries);
    assert_eq!(list.len(), 1);
    assert_eq!(
        get(&list[0].1, "AppName"),
        &Value::Str("Lantern Keeper (renamed)".into())
    );
}

#[test]
fn artwork_is_copied_into_the_grid_folder_under_the_app_id() {
    let dir = tempfile::tempdir().unwrap();
    let config = user_config(dir.path());
    let art_dir = dir.path().join("art");
    fs::create_dir_all(&art_dir).unwrap();
    for name in ["cover.png", "hero.jpg", "icon.png"] {
        fs::write(art_dir.join(name), name).unwrap();
    }
    let art = Artwork {
        cover: Some(art_dir.join("cover.png")),
        hero: Some(art_dir.join("hero.jpg")),
        icon: Some(art_dir.join("icon.png")),
        ..Artwork::default()
    };
    let plan = plan(&config, &request(art)).unwrap();
    apply(&plan, "1").unwrap();
    let grid = config.join("grid");
    let id = plan.appid;
    assert_eq!(
        fs::read_to_string(grid.join(format!("{id}p.png"))).unwrap(),
        "cover.png"
    );
    assert!(grid.join(format!("{id}_hero.jpg")).is_file());
    let icon = grid.join(format!("{id}_icon.png"));
    assert!(icon.is_file());
    let entries = vdf::parse(&fs::read(config.join("shortcuts.vdf")).unwrap()).unwrap();
    assert_eq!(
        get(&shortcuts(&entries)[0].1, "icon"),
        &Value::Str(icon.display().to_string())
    );

    let bad = Artwork {
        cover: Some(art_dir.join("cover.gif")),
        ..Artwork::default()
    };
    assert!(firekeeper_steam::plan(&config, &request(bad)).is_err());
}

#[test]
fn flatpak_steam_runs_firekeeper_on_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let config = user_config(dir.path());
    let mut req = request(Artwork::default());
    req.flatpak = true;
    req.program = PathBuf::from("/home/deck/my apps/firekeeper");
    let plan = plan(&config, &req).unwrap();
    assert_eq!(plan.exe, "\"flatpak-spawn\"");
    assert_eq!(
        plan.launch_options,
        "--host \"/home/deck/my apps/firekeeper\" launch 01a23243-797e-7141-b19e-f2bd61892fda"
    );
}

#[test]
fn a_file_firekeeper_cannot_read_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let config = user_config(dir.path());
    fs::write(config.join("shortcuts.vdf"), b"\x00shortcuts\x00\x09broken").unwrap();
    let err = plan(&config, &request(Artwork::default())).unwrap_err();
    assert!(err.to_string().contains("was not changed"), "{err}");
}

#[test]
fn installs_and_users_are_found_in_a_fake_home() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    if cfg!(windows) {
        return; // Windows uses Program Files, not the home folder.
    }
    assert!(find_installs(home).is_empty());
    let native = home.join(".local/share/Steam");
    let flatpak = home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
    for root in [&native, &flatpak] {
        fs::create_dir_all(root.join("userdata/0")).unwrap();
        fs::create_dir_all(root.join("userdata/12345678/config")).unwrap();
    }
    fs::create_dir_all(native.join("userdata/anonymous")).unwrap();
    let installs = find_installs(home);
    assert_eq!(installs.len(), 2);
    assert_eq!(installs[0].root, native);
    assert!(!installs[0].flatpak);
    assert!(installs[1].flatpak);
    assert_eq!(users(&native).unwrap(), vec!["12345678".to_owned()]);
}

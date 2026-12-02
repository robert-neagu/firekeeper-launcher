//! Scanning save folders into snapshots, and diffing snapshots.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use firekeeper_core::testing::hash_of;
use firekeeper_core::{FileEntry, Glob, PathContext, PathTemplate, SaveSource, SaveSpec};
use firekeeper_saves::snapshot::{ScanOptions, ScanReport, SkipReason, SnapshotError, diff, scan};

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn spec(paths: &[&str]) -> SaveSpec {
    SaveSpec {
        source: SaveSource::Manual,
        paths: paths.iter().map(|p| PathTemplate::new(*p)).collect(),
        include: vec![],
        exclude: vec![],
        registry: vec![],
    }
}

fn run(spec: &SaveSpec, home: &Path) -> ScanReport {
    let ctx = PathContext::new().with("home", home);
    scan(spec, &ctx, &ScanOptions::default()).unwrap()
}

/// (root, path) of every file found.
fn listed(report: &ScanReport) -> Vec<(String, String)> {
    report
        .snapshot
        .files
        .iter()
        .map(|f| (f.root.as_str().to_owned(), f.path.as_str().to_owned()))
        .collect()
}

fn pair(root: &str, path: &str) -> (String, String) {
    (root.to_owned(), path.to_owned())
}

#[test]
fn a_folder_brings_every_file_under_it() {
    let home = tempfile::tempdir().unwrap();
    let saves = home.path().join("saves");
    write(&saves.join("a.sav"), "aaa");
    write(&saves.join("slot2").join("b.sav"), "bb");

    let report = run(&spec(&["<home>/saves"]), home.path());
    assert_eq!(
        listed(&report),
        [
            pair("<home>/saves", "a.sav"),
            pair("<home>/saves", "slot2/b.sav")
        ]
    );
    let first = &report.snapshot.files[0];
    assert_eq!(first.size, 3);
    assert_eq!(first.hash, hash_of(b"aaa"));
    assert_eq!(report.snapshot.total_size, 5);
    assert_eq!(report.disk_paths[1], saves.join("slot2").join("b.sav"));
    assert!(report.skipped.is_empty());
    assert!(!report.too_large);
}

#[test]
fn a_single_file_is_stored_under_its_parent_folder() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join(".game").join("profile.dat"), "p");
    let report = run(&spec(&["<home>/.game/profile.dat"]), home.path());
    assert_eq!(listed(&report), [pair("<home>/.game", "profile.dat")]);
}

#[test]
fn glob_patterns_match_one_level_per_segment() {
    let home = tempfile::tempdir().unwrap();
    let saves = home.path().join("Saves");
    write(&saves.join("one.sav"), "1");
    write(&saves.join("two.sav"), "2");
    write(&saves.join("options.ini"), "o");
    write(&saves.join("deeper").join("three.sav"), "3");

    let report = run(&spec(&["<home>/Saves/*.sav"]), home.path());
    assert_eq!(
        listed(&report),
        [
            pair("<home>/Saves", "one.sav"),
            pair("<home>/Saves", "two.sav")
        ]
    );
}

#[test]
fn a_glob_matching_folders_brings_their_contents() {
    let home = tempfile::tempdir().unwrap();
    let studio = home.path().join("Studio");
    write(&studio.join("1111").join("slot.dat"), "a");
    write(&studio.join("1111").join("other.dat"), "x");
    write(&studio.join("2222").join("slot.dat"), "b");

    let per_user = run(&spec(&["<home>/Studio/*/slot.dat"]), home.path());
    assert_eq!(
        listed(&per_user),
        [
            pair("<home>/Studio", "1111/slot.dat"),
            pair("<home>/Studio", "2222/slot.dat")
        ]
    );

    let whole_folders = run(&spec(&["<home>/Studio/*"]), home.path());
    assert_eq!(whole_folders.snapshot.files.len(), 3);
}

#[test]
fn double_star_patterns_search_every_level() {
    let home = tempfile::tempdir().unwrap();
    write(
        &home
            .path()
            .join("data")
            .join("a")
            .join("b")
            .join("deep.sav"),
        "d",
    );
    write(&home.path().join("data").join("top.sav"), "t");
    write(&home.path().join("data").join("skip.txt"), "s");
    let report = run(&spec(&["<home>/data/**/*.sav"]), home.path());
    assert_eq!(
        listed(&report),
        [
            pair("<home>/data", "a/b/deep.sav"),
            pair("<home>/data", "top.sav")
        ]
    );
}

#[test]
fn escaped_glob_characters_match_real_names() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join("Saves [old]").join("x.sav"), "x");
    write(&home.path().join("Saves o").join("y.sav"), "y");
    let report = run(&spec(&["<home>/Saves [[]old[]]"]), home.path());
    assert_eq!(listed(&report), [pair("<home>", "Saves [old]/x.sav")]);
}

#[test]
fn include_and_exclude_apply_relative_to_the_root() {
    let home = tempfile::tempdir().unwrap();
    let saves = home.path().join("saves");
    write(&saves.join("slot1.sav"), "1");
    write(&saves.join("autosave.sav"), "a");
    write(&saves.join("readme.txt"), "r");
    let mut s = spec(&["<home>/saves"]);
    s.include = vec![Glob::new("*.sav")];
    s.exclude = vec![Glob::new("autosave*")];
    let report = run(&s, home.path());
    assert_eq!(listed(&report), [pair("<home>/saves", "slot1.sav")]);
    let mut excluded: Vec<_> = report
        .skipped
        .iter()
        .filter(|s| s.reason == SkipReason::Excluded)
        .map(|s| s.path.clone().unwrap())
        .collect();
    excluded.sort();
    assert_eq!(
        excluded,
        [saves.join("autosave.sav"), saves.join("readme.txt")]
    );
}

#[test]
fn a_file_another_spec_path_brings_in_is_not_reported_as_excluded() {
    let home = tempfile::tempdir().unwrap();
    let saves = home.path().join("saves");
    write(&saves.join("slot1.sav"), "1");
    write(&saves.join("cfg").join("options.ini"), "o");
    // `*.sav` leaves options.ini out of <home>/saves, but the second path
    // brings it in; nothing is excluded twice either.
    let mut s = spec(&["<home>/saves", "<home>/saves/cfg", "<home>/saves"]);
    s.include = vec![Glob::new("*.sav"), Glob::new("options.ini")];
    let report = run(&s, home.path());
    assert_eq!(report.snapshot.files.len(), 2, "{:?}", listed(&report));
    assert!(
        report
            .skipped
            .iter()
            .all(|s| s.reason != SkipReason::Excluded),
        "{:?}",
        report.skipped
    );
}

#[test]
fn overlapping_spec_paths_do_not_add_a_file_twice() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join("Saves").join("debug.sav"), "d");
    write(&home.path().join("Saves").join("main.sav"), "m");
    let report = run(
        &spec(&["<home>/Saves/*.sav", "<home>/Saves/debug.sav", "<home>"]),
        home.path(),
    );
    assert_eq!(
        listed(&report),
        [
            pair("<home>/Saves", "debug.sav"),
            pair("<home>/Saves", "main.sav")
        ]
    );
}

#[test]
fn missing_and_inapplicable_paths_are_reported_not_fatal() {
    let home = tempfile::tempdir().unwrap();
    let report = run(
        &spec(&["<home>/nothing-here", "<winDocuments>/Game", "<home>/../x"]),
        home.path(),
    );
    assert!(report.snapshot.files.is_empty());
    let reasons: Vec<_> = report.skipped.iter().map(|s| s.reason.clone()).collect();
    assert_eq!(reasons[0], SkipReason::Missing);
    assert_eq!(reasons[1], SkipReason::NotApplicable);
    assert!(matches!(reasons[2], SkipReason::InvalidTemplate(_)));
}

#[test]
fn large_specs_are_flagged() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join("big").join("data.bin"), "0123456789");
    let ctx = PathContext::new().with("home", home.path());
    let small_limit = ScanOptions {
        large_spec_bytes: 9,
    };
    let report = scan(&spec(&["<home>/big"]), &ctx, &small_limit).unwrap();
    assert!(report.too_large);
    let exact_limit = ScanOptions {
        large_spec_bytes: 10,
    };
    assert!(
        !scan(&spec(&["<home>/big"]), &ctx, &exact_limit)
            .unwrap()
            .too_large
    );
}

#[test]
fn bad_patterns_stop_the_scan() {
    let home = tempfile::tempdir().unwrap();
    let mut s = spec(&["<home>"]);
    s.exclude = vec![Glob::new("../*")];
    let ctx = PathContext::new().with("home", home.path());
    assert!(matches!(
        scan(&s, &ctx, &ScanOptions::default()),
        Err(SnapshotError::Pattern(_))
    ));
}

#[cfg(unix)]
#[test]
fn symlinks_inside_save_folders_are_skipped_not_followed() {
    let home = tempfile::tempdir().unwrap();
    let saves = home.path().join("saves");
    write(&saves.join("real.sav"), "r");
    write(&home.path().join("outside").join("secret"), "s");
    std::os::unix::fs::symlink(home.path().join("outside"), saves.join("link")).unwrap();
    let report = run(&spec(&["<home>/saves"]), home.path());
    assert_eq!(listed(&report), [pair("<home>/saves", "real.sav")]);
    assert_eq!(report.skipped[0].reason, SkipReason::Symlink);
    assert_eq!(report.skipped[0].path, Some(saves.join("link")));
}

#[cfg(unix)]
#[test]
fn unsafe_file_names_stop_the_scan() {
    let home = tempfile::tempdir().unwrap();
    // A backslash is legal in a Linux file name but would be a separator on
    // Windows, so it cannot be synced.
    write(&home.path().join("saves").join("a\\b.sav"), "x");
    let ctx = PathContext::new().with("home", home.path());
    let result = scan(&spec(&["<home>/saves"]), &ctx, &ScanOptions::default());
    assert!(matches!(result, Err(SnapshotError::UnsafeName { .. })));
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_file_names_stop_the_scan() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let home = tempfile::tempdir().unwrap();
    let saves = home.path().join("saves");
    fs::create_dir_all(&saves).unwrap();
    fs::write(saves.join(OsStr::from_bytes(b"bad\xff.sav")), "x").unwrap();
    let ctx = PathContext::new().with("home", home.path());
    let result = scan(&spec(&["<home>/saves"]), &ctx, &ScanOptions::default());
    assert!(matches!(result, Err(SnapshotError::NonUtf8Name(_))));
}

#[test]
fn hashes_are_deduplicated() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join("s").join("a"), "same");
    write(&home.path().join("s").join("b"), "same");
    let report = run(&spec(&["<home>/s"]), home.path());
    assert_eq!(report.snapshot.hashes(), [hash_of(b"same")]);
}

/// Scans `<home>/saves` after `change` has been applied to the folder.
fn snapshot_after(home: &Path, change: impl FnOnce(&PathBuf)) -> Vec<FileEntry> {
    change(&home.join("saves"));
    run(&spec(&["<home>/saves"]), home).snapshot.files
}

#[test]
fn diff_reports_added_changed_removed_and_unchanged_files() {
    let home = tempfile::tempdir().unwrap();
    let before = snapshot_after(home.path(), |saves| {
        write(&saves.join("kept.sav"), "same");
        write(&saves.join("edited.sav"), "old");
        write(&saves.join("deleted.sav"), "gone");
    });
    let after = snapshot_after(home.path(), |saves| {
        write(&saves.join("edited.sav"), "new contents");
        fs::remove_file(saves.join("deleted.sav")).unwrap();
        write(&saves.join("slot2").join("new.sav"), "fresh");
    });

    let d = diff(&before, &after);
    let names = |files: &[FileEntry]| {
        files
            .iter()
            .map(|f| f.path.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&d.added), ["slot2/new.sav"]);
    assert_eq!(names(&d.removed), ["deleted.sav"]);
    assert_eq!(names(&d.unchanged), ["kept.sav"]);
    assert_eq!(d.changed.len(), 1);
    let (old, new) = &d.changed[0];
    assert_eq!(old.path.as_str(), "edited.sav");
    assert_eq!(
        (old.hash, new.hash),
        (hash_of(b"old"), hash_of(b"new contents"))
    );
    assert!(!d.is_empty());
}

#[test]
fn a_new_mtime_with_the_same_contents_is_not_a_change() {
    let home = tempfile::tempdir().unwrap();
    let before = snapshot_after(home.path(), |saves| write(&saves.join("a.sav"), "same"));
    let mut after = before.clone();
    after[0].mtime = firekeeper_core::Timestamp::now();
    let d = diff(&before, &after);
    assert!(d.is_empty());
    assert_eq!(d.unchanged.len(), 1);
}

#[test]
fn diff_against_nothing_adds_everything() {
    let home = tempfile::tempdir().unwrap();
    let files = snapshot_after(home.path(), |saves| {
        write(&saves.join("a"), "1");
        write(&saves.join("b"), "2");
    });
    let d = diff(&[], &files);
    assert_eq!(d.added.len(), 2);
    assert!(diff(&files, &files).is_empty());
}

#[test]
fn store_bookkeeping_files_are_skipped_and_reported() {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join("saves/slot1.sav"), "progress");
    write(
        &home.path().join("saves/steam_autocloud.vdf"),
        "\"steam_autocloud.vdf\"",
    );
    write(
        &home.path().join("saves/farm/STEAM_AUTOCLOUD.VDF"),
        "any case",
    );

    let report = run(&spec(&["<home>/saves"]), home.path());

    assert_eq!(listed(&report), [pair("<home>/saves", "slot1.sav")]);
    let skipped: Vec<_> = report
        .skipped
        .iter()
        .filter(|s| s.reason == SkipReason::StoreMetadata)
        .map(|s| s.path.clone().unwrap())
        .collect();
    assert_eq!(skipped.len(), 2);
    assert!(skipped.contains(&home.path().join("saves/steam_autocloud.vdf")));
}

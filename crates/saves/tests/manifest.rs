//! Manifest parsing, lookup, translation, caching and the locator, against a
//! small hand-written fixture.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use firekeeper_core::{
    DeviceId, Game, GameId, GameKind, Install, LaunchSpec, PathContext, PathTemplate, RegistryKey,
    RunnerConfig, SaveLocator, SaveSource, Timestamp,
};
use firekeeper_saves::manifest::cache::{CacheInfo, ManifestCache, REFRESH_AFTER_SECS};
use firekeeper_saves::manifest::{Manifest, ManifestLocator, ManifestMatch};

const FIXTURE: &str = include_str!("fixtures/manifest.yaml");

fn manifest() -> Manifest {
    Manifest::parse(FIXTURE).unwrap()
}

fn exact(name: &str) -> ManifestMatch {
    ManifestMatch::Exact { name: name.into() }
}

#[test]
fn parses_games_but_not_aliases() {
    assert_eq!(manifest().len(), 7);
}

#[test]
fn exact_and_normalised_matches() {
    let m = manifest();
    assert_eq!(m.lookup("Ember Quest"), exact("Ember Quest"));
    assert_eq!(m.lookup("ember quest"), exact("Ember Quest"));
    assert_eq!(
        m.lookup("Lantern Keeper™ - Director's Cut"),
        exact("Lantern Keeper: Director's Cut")
    );
}

#[test]
fn aliases_lead_to_the_real_entry() {
    let m = manifest();
    assert_eq!(m.lookup("EQ"), exact("Ember Quest"));
    assert_eq!(
        m.save_spec("EQ").unwrap().source,
        SaveSource::Manifest {
            name: "Ember Quest".into()
        }
    );
}

#[test]
fn typos_give_fuzzy_candidates_best_first() {
    let ManifestMatch::Fuzzy { candidates } = manifest().lookup("Ember Qest") else {
        panic!("expected a fuzzy match");
    };
    assert_eq!(candidates[0].name, "Ember Quest");
    assert!(candidates.iter().any(|c| c.name == "Ember Quest II"));
    assert!(candidates.windows(2).all(|w| w[0].score >= w[1].score));
}

#[test]
fn titles_that_normalise_alike_are_not_picked_silently() {
    let ManifestMatch::Fuzzy { candidates } = manifest().lookup("twin a") else {
        panic!("two entries normalise to `twin a`; the user must choose");
    };
    let names: Vec<_> = candidates.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Twin A", "Twin-A!"]);
}

#[test]
fn unrelated_titles_do_not_match() {
    assert_eq!(
        manifest().lookup("Completely Different"),
        ManifestMatch::NoMatch
    );
    assert_eq!(manifest().lookup("™"), ManifestMatch::NoMatch);
}

#[test]
fn save_spec_keeps_saves_and_translates_paths() {
    let spec = manifest().save_spec("Ember Quest").unwrap();
    let paths: Vec<_> = spec.paths.iter().map(PathTemplate::as_str).collect();
    // Sorted as in the manifest's map; config-only, macOS-only and Steam
    // userdata paths are dropped.
    assert_eq!(
        paths,
        [
            "<root>/Saves/*.sav",
            "<winDocuments>/My Games/Ember Quest",
            "<xdgData>/EmberQuest",
        ]
    );
    assert!(spec.registry.is_empty());

    let ii = manifest().save_spec("Ember Quest II").unwrap();
    assert_eq!(ii.paths[0].as_str(), "<winAppData>/Ember Studio/*/slot.dat");
}

#[test]
fn save_spec_includes_registry_saves_and_fixes_backslashes() {
    let spec = manifest()
        .save_spec("Lantern Keeper: Director's Cut")
        .unwrap();
    assert_eq!(spec.paths[0].as_str(), "<home>/Saved Games/Lantern Keeper");
    assert_eq!(
        spec.registry,
        [RegistryKey::new(
            "HKEY_CURRENT_USER/Software/Lantern Studio/Lantern Keeper"
        )]
    );
}

#[test]
fn entries_without_usable_saves_have_no_spec() {
    let m = manifest();
    assert!(m.save_spec("Only Settings").is_none());
    assert!(m.save_spec("No Saves Known").is_none());
    assert!(m.save_spec("Not In Manifest").is_none());
}

#[test]
fn rejects_malformed_yaml() {
    assert!(Manifest::parse("Game: [unclosed").is_err());
    assert!(Manifest::parse("- just\n- a list\n").is_err());
}

fn game(title: &str) -> Game {
    Game {
        id: GameId::generate(),
        title: title.into(),
        kind: GameKind::Native,
        save_spec: None,
        cover: None,
        created_at: Timestamp::now(),
    }
}

fn install(game: &Game, root: PathBuf) -> Install {
    Install {
        game: game.id,
        device: DeviceId::generate(),
        launch: LaunchSpec {
            executable: root.join("game"),
            args: vec![],
            env: Default::default(),
            working_dir: None,
            runner: RunnerConfig::Native,
        },
        root,
        rom: None,
        version: None,
    }
}

#[test]
fn locator_detects_exact_matches_only() {
    let locator = ManifestLocator::new(manifest());
    let root = PathBuf::from("games").join("ember");

    let ember = game("Ember Quest");
    assert!(
        locator
            .detect(&ember, &install(&ember, root.clone()))
            .is_some()
    );

    let typo = game("Ember Qest");
    assert!(locator.detect(&typo, &install(&typo, root)).is_none());
}

#[test]
fn locator_resolves_what_applies_on_this_device() {
    let locator = ManifestLocator::new(manifest());
    let spec = manifest().save_spec("Ember Quest").unwrap();
    let root = PathBuf::from("games").join("ember");
    let data = PathBuf::from("home").join(".local").join("share");
    // A Linux-style context: <root> and <xdgData> only.
    let ctx = PathContext::new()
        .with("root", root.clone())
        .with("xdgData", data.clone());
    let paths = locator.resolve(&spec, &ctx).unwrap();
    assert_eq!(
        paths,
        [root.join("Saves").join("*.sav"), data.join("EmberQuest")]
    );
}

#[test]
fn locator_can_swap_in_a_new_manifest() {
    let locator = ManifestLocator::new(Manifest::default());
    let ember = game("Ember Quest");
    let inst = install(&ember, PathBuf::from("x"));
    assert!(locator.detect(&ember, &inst).is_none());
    locator.replace(manifest());
    assert!(locator.detect(&ember, &inst).is_some());
}

#[test]
fn cache_stores_loads_and_tracks_age() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ManifestCache::new(dir.path().join("cache"));
    let t0 = Timestamp::from_unix_nanos(1_800_000_000_000_000_000).unwrap();

    assert!(cache.load().unwrap().is_none());
    assert!(cache.is_stale(t0).unwrap(), "an empty cache is stale");

    cache.store(FIXTURE, Some("\"abc\"".into()), t0).unwrap();
    assert_eq!(cache.load().unwrap().unwrap().len(), 7);
    assert_eq!(
        cache.info().unwrap(),
        Some(CacheInfo {
            etag: Some("\"abc\"".into()),
            fetched_at: t0
        })
    );

    let week = i128::from(REFRESH_AFTER_SECS) * 1_000_000_000;
    let almost = Timestamp::from_unix_nanos(t0.unix_nanos() + week).unwrap();
    let after = Timestamp::from_unix_nanos(t0.unix_nanos() + week + 1).unwrap();
    assert!(!cache.is_stale(almost).unwrap());
    assert!(cache.is_stale(after).unwrap());

    // A 304 Not Modified keeps the ETag and resets the age.
    cache.touch(after).unwrap();
    assert!(!cache.is_stale(after).unwrap());
    assert_eq!(
        cache.info().unwrap().unwrap().etag.as_deref(),
        Some("\"abc\"")
    );
}

#[test]
fn a_broken_download_never_replaces_a_good_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ManifestCache::new(dir.path());
    let t0 = Timestamp::now();
    cache.store(FIXTURE, None, t0).unwrap();

    assert!(
        cache
            .store("Game: [unclosed", Some("new".into()), t0)
            .is_err()
    );
    assert_eq!(cache.load().unwrap().unwrap().len(), 7);
    assert_eq!(cache.info().unwrap().unwrap().etag, None);
}

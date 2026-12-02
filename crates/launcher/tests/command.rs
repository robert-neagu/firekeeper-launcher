//! What each runner would run, worked out without starting anything.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use firekeeper_core::{Error, LaunchSpec, RunnerConfig};
use firekeeper_launcher::CommandPlan;

fn spec(runner: RunnerConfig) -> LaunchSpec {
    LaunchSpec {
        executable: PathBuf::from("games").join("Ember").join("ember.exe"),
        args: vec!["--fullscreen".into(), "a b".into()],
        env: BTreeMap::from([
            ("DXVK_HUD".to_owned(), "fps".to_owned()),
            ("WINEPREFIX".to_owned(), "user wins".to_owned()),
        ]),
        working_dir: None,
        runner,
    }
}

fn os(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[test]
fn native_runs_the_executable_in_its_folder() {
    let plan = CommandPlan::native(&spec(RunnerConfig::Native)).unwrap();
    assert_eq!(
        plan.program,
        PathBuf::from("games").join("Ember").join("ember.exe")
    );
    assert_eq!(plan.args, os(&["--fullscreen", "a b"]));
    assert_eq!(plan.working_dir, PathBuf::from("games").join("Ember"));
    assert_eq!(plan.env["DXVK_HUD"], OsString::from("fps"));
}

#[test]
fn wine_wraps_the_executable_and_the_spec_env_wins() {
    let mut s = spec(RunnerConfig::Wine {
        wine: None,
        prefix: PathBuf::from("prefixes").join("ember"),
    });
    s.working_dir = Some(PathBuf::from("elsewhere"));
    let plan = CommandPlan::wine(&s).unwrap();
    assert_eq!(plan.program, PathBuf::from("wine"));
    let exe = s.executable.clone().into_os_string();
    assert_eq!(plan.args, [exe, "--fullscreen".into(), "a b".into()]);
    assert_eq!(plan.working_dir, PathBuf::from("elsewhere"));
    // The game's own settings override the runner's.
    assert_eq!(plan.env["WINEPREFIX"], OsString::from("user wins"));
}

#[test]
fn proton_runs_through_the_proton_script() {
    let proton = PathBuf::from("steam").join("Proton 9.0");
    let prefix = PathBuf::from("compatdata").join("3480");
    let plan = CommandPlan::proton(
        &spec(RunnerConfig::Proton {
            proton: proton.clone(),
            prefix: prefix.clone(),
        }),
        &PathBuf::from("steam"),
    )
    .unwrap();
    assert_eq!(plan.program, proton.join("proton"));
    assert_eq!(plan.args[0], OsString::from("run"));
    assert_eq!(plan.env["STEAM_COMPAT_DATA_PATH"], prefix.into_os_string());
    assert_eq!(
        plan.env["STEAM_COMPAT_CLIENT_INSTALL_PATH"],
        OsString::from("steam")
    );
}

#[test]
fn plans_refuse_the_wrong_kind_of_game() {
    let native = spec(RunnerConfig::Native);
    assert!(matches!(
        CommandPlan::wine(&native),
        Err(Error::InvalidData(_))
    ));
    assert!(matches!(
        CommandPlan::proton(&native, &PathBuf::from("steam")),
        Err(Error::InvalidData(_))
    ));
    let wine = spec(RunnerConfig::Wine {
        wine: None,
        prefix: PathBuf::from("p"),
    });
    assert!(matches!(
        CommandPlan::native(&wine),
        Err(Error::InvalidData(_))
    ));
}

#[test]
fn a_bare_executable_name_needs_a_working_folder() {
    let mut s = spec(RunnerConfig::Native);
    s.executable = PathBuf::from("ember");
    assert!(matches!(
        CommandPlan::native(&s),
        Err(Error::InvalidData(_))
    ));
    s.working_dir = Some(PathBuf::from("games"));
    assert!(CommandPlan::native(&s).is_ok());
}

//! Runners start real (harmless) processes: this test binary run again in
//! a helper role, never a game. A "parent" starts a "child" and exits at
//! once, like a game launcher; the game counts as exited only when the
//! child has finished too.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use firekeeper_core::{Error, LaunchSpec, Runner, RunnerConfig};
use firekeeper_launcher::NativeRunner;

const ROLE: &str = "FK_TEST_ROLE";
const OUT: &str = "FK_TEST_OUT";
const CHILD_MS: u64 = 1500;
const POLL: Duration = Duration::from_millis(50);

/// Not a real test: the body of the helper processes. Does nothing in a
/// normal test run.
#[test]
fn helper_process() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let out = PathBuf::from(std::env::var(OUT).unwrap());
    match role.as_str() {
        // Starts a child and quits at once, with code 7.
        "parent" | "parent-clearing-env" => {
            let mut child = helper_command("child", &out);
            if role == "parent-clearing-env" {
                // The child loses the launch marker; it can only be found
                // through its parent, so the parent stays a moment.
                let keep: Vec<(String, String)> = [ROLE, OUT, "PATH", "SystemRoot"]
                    .iter()
                    .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
                    .collect();
                child.env_clear().envs(keep).env(ROLE, "child");
            }
            detach(&mut child);
            child.spawn().unwrap();
            if role == "parent-clearing-env" {
                std::thread::sleep(Duration::from_millis(400));
            }
            std::process::exit(7);
        }
        "child" => {
            std::thread::sleep(Duration::from_millis(CHILD_MS));
            std::fs::write(&out, "child finished").unwrap();
            std::process::exit(0);
        }
        "quick" => std::process::exit(3),
        // Stays around like a Wine service (killed by the test).
        "linger" => {
            std::thread::sleep(Duration::from_secs(30));
            std::process::exit(0);
        }
        other => panic!("unknown role {other}"),
    }
}

/// This test binary, running only `helper_process`.
fn helper_command(role: &str, out: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(helper_args()).env(ROLE, role).env(OUT, out);
    command
}

fn helper_args() -> Vec<String> {
    [
        "helper_process",
        "--exact",
        "--test-threads=1",
        "--nocapture",
        "-q",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Starts the child in a process group of its own, as launchers that
/// detach do.
fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

fn spec(role: &str, out: &Path) -> LaunchSpec {
    LaunchSpec {
        executable: std::env::current_exe().unwrap(),
        args: helper_args(),
        env: BTreeMap::from([
            (ROLE.to_owned(), role.to_owned()),
            (OUT.to_owned(), out.display().to_string()),
        ]),
        working_dir: None,
        runner: RunnerConfig::Native,
    }
}

#[tokio::test]
async fn waits_for_a_child_the_launcher_left_behind() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("child.txt");
    let started = Instant::now();
    let game = NativeRunner::new()
        .with_poll_interval(POLL)
        .launch(&spec("parent", &out))
        .unwrap();
    assert!(game.pid().is_some());
    let exit = game.wait().await.unwrap();
    assert_eq!(exit.code, Some(7));
    assert!(
        out.exists(),
        "the game was reported as exited while its child still ran"
    );
    assert!(started.elapsed() >= Duration::from_millis(CHILD_MS));
}

#[tokio::test]
async fn follows_a_child_that_clears_its_environment() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("child.txt");
    let game = NativeRunner::new()
        .with_poll_interval(POLL)
        .launch(&spec("parent-clearing-env", &out))
        .unwrap();
    let exit = game.wait().await.unwrap();
    assert_eq!(exit.code, Some(7));
    assert!(
        out.exists(),
        "the game was reported as exited while its child still ran"
    );
}

#[tokio::test]
async fn a_game_without_children_exits_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let exit = NativeRunner::new()
        .with_poll_interval(POLL)
        .launch(&spec("quick", &dir.path().join("unused")))
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(exit.code, Some(3));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_missing_executable_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec("quick", &dir.path().join("unused"));
    spec.executable = dir.path().join("no-such-game");
    let err = NativeRunner::new().launch(&spec).unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err:?}");
}

#[test]
fn a_runner_refuses_another_runner_s_game() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec("quick", &dir.path().join("unused"));
    spec.runner = RunnerConfig::Wine {
        wine: None,
        prefix: dir.path().join("pfx"),
    };
    let err = NativeRunner::new().launch(&spec).unwrap_err();
    assert!(matches!(err, Error::InvalidData(_)), "{err:?}");
}

/// Wine and Proton are replaced by small scripts that record how they were
/// called; no Wine or Proton is needed.
#[cfg(target_os = "linux")]
mod linux {
    use std::os::unix::fs::PermissionsExt;

    use firekeeper_launcher::{ProtonRunner, WineRunner};

    use super::*;

    /// Launches, retrying while Linux says "text file busy": a script
    /// written moments ago cannot be executed while another test thread is
    /// between fork and exec with it still open.
    fn launch(runner: &dyn Runner, spec: &LaunchSpec) -> firekeeper_core::RunningGame {
        for _ in 0..100 {
            match runner.launch(spec) {
                Err(Error::Io(err)) if err.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                other => return other.unwrap(),
            }
        }
        panic!("the script stayed busy");
    }

    /// A script that writes its arguments and the variables to `out`.
    fn recorder(path: &Path, out: &Path) {
        let script = format!(
            "#!/bin/sh\n{{ echo \"args:$*\"; echo \"pwd:$(pwd)\"; env | grep -E \
             '^(WINEPREFIX|STEAM_COMPAT_|FIREKEEPER_LAUNCH_ID|MY_VAR)' | sort; }} > '{}'\n",
            out.display()
        );
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn windows_game(dir: &Path, runner: RunnerConfig) -> LaunchSpec {
        LaunchSpec {
            executable: dir.join("Game").join("game.exe"),
            args: vec!["-windowed".into()],
            env: BTreeMap::from([("MY_VAR".to_owned(), "1".to_owned())]),
            working_dir: Some(dir.to_path_buf()),
            runner,
        }
    }

    #[tokio::test]
    async fn wine_gets_the_exe_and_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("called.txt");
        let wine = dir.path().join("fake-wine");
        recorder(&wine, &out);
        let prefix = dir.path().join("prefix");
        let spec = windows_game(
            dir.path(),
            RunnerConfig::Wine {
                wine: Some(wine),
                prefix: prefix.clone(),
            },
        );
        let exit = launch(&WineRunner::new().with_poll_interval(POLL), &spec)
            .wait()
            .await
            .unwrap();
        assert_eq!(exit.code, Some(0));
        let called = std::fs::read_to_string(&out).unwrap();
        let exe = dir.path().join("Game").join("game.exe");
        assert!(
            called.contains(&format!("args:{} -windowed", exe.display())),
            "{called}"
        );
        assert!(
            called.contains(&format!("WINEPREFIX={}", prefix.display())),
            "{called}"
        );
        assert!(called.contains("MY_VAR=1"), "{called}");
        assert!(called.contains("FIREKEEPER_LAUNCH_ID="), "{called}");
        assert!(
            called.contains(&format!("pwd:{}", dir.path().display())),
            "{called}"
        );
    }

    /// A fake Wine that leaves a `wineserver` behind, as Wine does for a
    /// few seconds (or much longer with a persistence setting).
    #[tokio::test]
    async fn a_lingering_wineserver_does_not_keep_the_game_running() {
        let dir = tempfile::tempdir().unwrap();
        // A process named `wineserver`: this test binary in the "linger"
        // role, started through a link with that name.
        let wineserver = dir.path().join("wineserver");
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &wineserver).unwrap();
        let pid_file = dir.path().join("wineserver.pid");
        let wine = dir.path().join("fake-wine");
        std::fs::write(
            &wine,
            format!(
                "#!/bin/sh\n{ROLE}=linger {OUT}='{}' '{}' {} &\necho $! > '{}'\nexit 0\n",
                dir.path().join("linger.txt").display(),
                wineserver.display(),
                helper_args().join(" "),
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wine, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = windows_game(
            dir.path(),
            RunnerConfig::Wine {
                wine: Some(wine),
                prefix: dir.path().join("prefix"),
            },
        );
        let started = Instant::now();
        let exit = launch(&WineRunner::new().with_poll_interval(POLL), &spec)
            .wait()
            .await
            .unwrap();
        let took = started.elapsed();
        // Clean up the lingering process before checking anything.
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let still_there = Path::new("/proc").join(pid.trim()).exists();
        let _ = Command::new("kill").arg(pid.trim()).status();
        assert_eq!(exit.code, Some(0));
        assert!(
            still_there,
            "the fake wineserver should still have been running"
        );
        assert!(
            took < Duration::from_secs(10),
            "waited {took:?} for wineserver"
        );
    }

    #[tokio::test]
    async fn proton_runs_the_exe_with_steam_s_variables() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("called.txt");
        let proton = dir.path().join("Proton 9.0");
        std::fs::create_dir_all(&proton).unwrap();
        recorder(&proton.join("proton"), &out);
        let steam = dir.path().join("steam");
        let compat = dir.path().join("compatdata").join("3480");
        let spec = windows_game(
            dir.path(),
            RunnerConfig::Proton {
                proton,
                prefix: compat.clone(),
            },
        );
        launch(
            &ProtonRunner::new()
                .with_steam_root(&steam)
                .with_poll_interval(POLL),
            &spec,
        )
        .wait()
        .await
        .unwrap();
        let called = std::fs::read_to_string(&out).unwrap();
        let exe = dir.path().join("Game").join("game.exe");
        assert!(
            called.contains(&format!("args:run {} -windowed", exe.display())),
            "{called}"
        );
        assert!(
            called.contains(&format!("STEAM_COMPAT_DATA_PATH={}", compat.display())),
            "{called}"
        );
        assert!(
            called.contains(&format!(
                "STEAM_COMPAT_CLIENT_INSTALL_PATH={}",
                steam.display()
            )),
            "{called}"
        );
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn proton_and_wine_are_linux_only() {
    use firekeeper_launcher::{ProtonRunner, WineRunner};
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec("quick", &dir.path().join("unused"));
    spec.runner = RunnerConfig::Wine {
        wine: None,
        prefix: dir.path().join("pfx"),
    };
    assert!(matches!(
        WineRunner::new().launch(&spec),
        Err(Error::NotAllowed(_))
    ));
    spec.runner = RunnerConfig::Proton {
        proton: dir.path().join("proton"),
        prefix: dir.path().join("compat"),
    };
    assert!(matches!(
        ProtonRunner::new()
            .with_steam_root(dir.path())
            .launch(&spec),
        Err(Error::NotAllowed(_))
    ));
}

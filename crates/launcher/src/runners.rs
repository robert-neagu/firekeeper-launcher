//! The native, Proton and Wine runners.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use firekeeper_core::{Error, GameExit, LaunchSpec, Result, Runner, RunningGame};
use tokio::sync::oneshot;

use crate::LAUNCH_ID_ENV;
use crate::command::CommandPlan;
use crate::tree::{DEFAULT_POLL_INTERVAL, TreeWatcher};

/// Starts executables directly.
#[derive(Debug, Clone)]
pub struct NativeRunner {
    poll: Duration,
}

impl NativeRunner {
    /// A native runner.
    pub fn new() -> Self {
        Self {
            poll: DEFAULT_POLL_INTERVAL,
        }
    }

    /// Reads the process list this often while the game runs (tests use a
    /// short interval).
    pub fn with_poll_interval(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }
}

impl Default for NativeRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl Runner for NativeRunner {
    fn id(&self) -> &'static str {
        "native"
    }

    fn launch(&self, spec: &LaunchSpec) -> Result<RunningGame> {
        start(&CommandPlan::native(spec)?, self.poll)
    }
}

/// Runs Windows games through a Proton build, as Steam does (Linux only).
#[derive(Debug, Clone)]
pub struct ProtonRunner {
    steam_root: Option<PathBuf>,
    poll: Duration,
}

impl ProtonRunner {
    /// A Proton runner that finds the Steam folder when it launches.
    pub fn new() -> Self {
        Self {
            steam_root: None,
            poll: DEFAULT_POLL_INTERVAL,
        }
    }

    /// Uses this Steam folder (Proton reads `STEAM_COMPAT_CLIENT_INSTALL_PATH`).
    pub fn with_steam_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.steam_root = Some(root.into());
        self
    }

    /// Reads the process list this often while the game runs.
    pub fn with_poll_interval(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }

    fn steam_root(&self) -> Result<PathBuf> {
        if let Some(root) = &self.steam_root {
            return Ok(root.clone());
        }
        let home =
            dirs::home_dir().ok_or_else(|| Error::NotFound("this user's home folder".into()))?;
        find_steam_root(&home).ok_or_else(|| {
            Error::NotFound(
                "the Steam folder (looked in ~/.steam/steam, ~/.local/share/Steam and the \
                 Flatpak folder); Proton needs it"
                    .into(),
            )
        })
    }
}

impl Default for ProtonRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// Where Steam is installed under `home`, if anywhere.
pub(crate) fn find_steam_root(home: &Path) -> Option<PathBuf> {
    [
        home.join(".steam").join("steam"),
        home.join(".local").join("share").join("Steam"),
        home.join(".var")
            .join("app")
            .join("com.valvesoftware.Steam")
            .join(".local")
            .join("share")
            .join("Steam"),
    ]
    .into_iter()
    .find(|dir| dir.is_dir())
}

impl Runner for ProtonRunner {
    fn id(&self) -> &'static str {
        "proton"
    }

    fn launch(&self, spec: &LaunchSpec) -> Result<RunningGame> {
        linux_only("Proton")?;
        start(&CommandPlan::proton(spec, &self.steam_root()?)?, self.poll)
    }
}

/// Runs Windows games through Wine (Linux only).
#[derive(Debug, Clone)]
pub struct WineRunner {
    poll: Duration,
}

impl WineRunner {
    /// A Wine runner.
    pub fn new() -> Self {
        Self {
            poll: DEFAULT_POLL_INTERVAL,
        }
    }

    /// Reads the process list this often while the game runs.
    pub fn with_poll_interval(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }
}

impl Default for WineRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl Runner for WineRunner {
    fn id(&self) -> &'static str {
        "wine"
    }

    fn launch(&self, spec: &LaunchSpec) -> Result<RunningGame> {
        linux_only("Wine")?;
        start(&CommandPlan::wine(spec)?, self.poll)
    }
}

fn linux_only(what: &str) -> Result<()> {
    if cfg!(target_os = "linux") {
        Ok(())
    } else {
        Err(Error::NotAllowed(format!(
            "{what} is only used on Linux; run the game natively here"
        )))
    }
}

/// Starts `plan` and watches its process tree on a thread of its own.
fn start(plan: &CommandPlan, poll: Duration) -> Result<RunningGame> {
    let launch_id = uuid::Uuid::now_v7().to_string();
    let mut command = Command::new(&plan.program);
    command
        .args(&plan.args)
        .envs(&plan.env)
        .env(LAUNCH_ID_ENV, &launch_id)
        .current_dir(&plan.working_dir);
    let child = command.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => {
            Error::NotFound(format!("cannot start {}: {err}", plan.program.display()))
        }
        _ => Error::Io(err),
    })?;
    let pid = child.id();
    let (sender, receiver) = oneshot::channel();
    std::thread::Builder::new()
        .name(format!("firekeeper-watch-{pid}"))
        .spawn(move || {
            // The receiver may be gone if nobody waits; that is fine.
            let _ = sender.send(watch(child, &launch_id, poll));
        })
        .map_err(Error::Io)?;
    Ok(RunningGame::new(Some(pid), receiver))
}

/// Waits for the main process, then for every other process of the game.
fn watch(mut child: Child, launch_id: &str, poll: Duration) -> Result<GameExit> {
    let mut tree = TreeWatcher::new(LAUNCH_ID_ENV, launch_id, child.id());
    let code = loop {
        // Polling while the main process runs records its children by
        // parent, in case they clear the environment.
        tree.poll();
        if let Some(status) = child.try_wait()? {
            break status.code();
        }
        std::thread::sleep(poll);
    };
    loop {
        let left = tree.poll();
        if left.game == 0 {
            if left.helpers > 0 {
                tracing::debug!(
                    helpers = left.helpers,
                    "only Wine helper processes are left; the game has exited"
                );
            }
            break;
        }
        tracing::debug!(
            left = left.game,
            "game's main process exited; waiting for the rest"
        );
        std::thread::sleep(poll);
    }
    Ok(GameExit { code })
}

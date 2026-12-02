//! Telling when a game's whole process tree has exited.
//!
//! A process belongs to the game if it carries the launch's
//! [`LAUNCH_ID_ENV`](crate::LAUNCH_ID_ENV) value, or if its parent belongs
//! to the game. Processes are remembered by ID and start time, so a
//! process keeps belonging after its parent exits (it is then re-parented),
//! and a new process that happens to reuse an ID does not.
//!
//! **Wine helpers.** Wine and Proton start service processes for a prefix
//! (`wineserver`, `services.exe`, `winedevice.exe`, `explorer.exe`, …) that
//! inherit the launch marker and can outlive the game by seconds or, for
//! `wineserver` with a long persistence setting, much longer. On Linux they
//! are listed in [`WINE_HELPERS`] and do not keep a game "running": the
//! game has exited when only helpers are left. On Windows the list is empty,
//! because a real `explorer.exe` or `services.exe` is never started by a
//! game, and a game process named like one must still count.
//!
//! Limits: the process list is polled, so a process that clears its
//! environment *and* whose parent exits before any poll sees that parent
//! is missed. Launchers that start the game and quit usually keep the
//! environment, so the marker still finds the game. Processes of other
//! users, whose environment cannot be read, are only found through their
//! parent. A Linux game whose own executable has a helper's name would be
//! ignored.
//!
//! The decision itself is [`ProcessTree::update`], which works on plain
//! [`ProcessInfo`] snapshots so it can be tested with made-up trees;
//! [`TreeWatcher`] feeds it the real process list.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

/// How often the process list is read by default.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Processes Wine and Proton keep running for a prefix, by lower-case name.
/// They never keep a game "running" on Linux.
pub const WINE_HELPERS: &[&str] = &[
    "wineserver",
    "wineserver64",
    "winedevice.exe",
    "services.exe",
    "plugplay.exe",
    "explorer.exe",
    "rpcss.exe",
    "svchost.exe",
    "winemenubuilder.exe",
    "conhost.exe",
    "tabtip.exe",
    "mscorsvw.exe",
];

/// The helper names that apply on this OS: [`WINE_HELPERS`] on Linux,
/// none elsewhere.
pub fn helpers_for_this_os() -> &'static [&'static str] {
    if cfg!(target_os = "linux") {
        WINE_HELPERS
    } else {
        &[]
    }
}

/// One running process, as the tree logic sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    /// Process ID.
    pub pid: u32,
    /// When it started (seconds since the epoch); with `pid`, identifies it.
    pub start_time: u64,
    /// Parent process ID, if known.
    pub parent: Option<u32>,
    /// Its name as the OS reports it (on Linux, at most 15 characters).
    pub name: String,
    /// The last part of its first command-line argument, which for Wine
    /// processes is the Windows program (`C:\windows\system32\services.exe`).
    pub command: Option<String>,
    /// Whether its environment carries this launch's marker.
    pub has_marker: bool,
}

/// How many processes of the game are left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Remaining {
    /// Processes that keep the game running.
    pub game: usize,
    /// Wine helpers, which do not.
    pub helpers: usize,
}

/// One process: its ID and start time.
type Key = (u32, u64);

/// The bookkeeping of one launch's tree, independent of where the process
/// list comes from.
#[derive(Debug, Clone)]
pub struct ProcessTree {
    helpers: &'static [&'static str],
    /// Every process seen as part of the game.
    known: HashSet<Key>,
}

impl ProcessTree {
    /// A tree that treats processes with these names as helpers.
    pub fn new(helpers: &'static [&'static str]) -> Self {
        Self {
            helpers,
            known: HashSet::new(),
        }
    }

    /// Records the launched process `root` as part of the game.
    pub fn add_root(&mut self, processes: &[ProcessInfo], root: u32) {
        if let Some(process) = processes.iter().find(|p| p.pid == root) {
            self.known.insert((root, process.start_time));
        }
    }

    /// Takes a new list of running processes and returns what is left of
    /// the game.
    pub fn update(&mut self, processes: &[ProcessInfo]) -> Remaining {
        let by_key: HashMap<Key, &ProcessInfo> = processes
            .iter()
            .map(|p| ((p.pid, p.start_time), p))
            .collect();

        // Known processes still running, and those carrying the marker.
        let mut members: HashSet<Key> = self
            .known
            .iter()
            .filter(|key| by_key.contains_key(key))
            .copied()
            .collect();
        members.extend(
            processes
                .iter()
                .filter(|p| p.has_marker)
                .map(|p| (p.pid, p.start_time)),
        );
        // Children of members, until nothing new is found.
        let mut children: HashMap<u32, Vec<Key>> = HashMap::new();
        for process in processes {
            if let Some(parent) = process.parent {
                children
                    .entry(parent)
                    .or_default()
                    .push((process.pid, process.start_time));
            }
        }
        let mut queue: Vec<Key> = members.iter().copied().collect();
        while let Some((pid, _)) = queue.pop() {
            for child in children.get(&pid).into_iter().flatten() {
                if members.insert(*child) {
                    queue.push(*child);
                }
            }
        }

        self.known.extend(members.iter().copied());
        let mut remaining = Remaining::default();
        for key in &members {
            match by_key.get(key) {
                Some(process) if self.is_helper(process) => remaining.helpers += 1,
                _ => remaining.game += 1,
            }
        }
        remaining
    }

    /// Whether `process` is one of the helpers, by its name or its command.
    pub fn is_helper(&self, process: &ProcessInfo) -> bool {
        let name = process.name.to_ascii_lowercase();
        let command = process.command.as_deref().map(str::to_ascii_lowercase);
        self.helpers.iter().any(|helper| {
            name == *helper
                // Linux cuts process names to 15 characters.
                || (name.len() == 15 && helper.starts_with(name.as_str()))
                || command.as_deref() == Some(*helper)
        })
    }
}

/// Follows one launch's process tree on this computer.
pub struct TreeWatcher {
    marker: String,
    system: System,
    tree: ProcessTree,
}

impl TreeWatcher {
    /// Follows the processes whose environment holds `name=value`, starting
    /// from the main process `root`, ignoring [`helpers_for_this_os`].
    pub fn new(name: &str, value: &str, root: u32) -> Self {
        let mut watcher = Self {
            marker: format!("{name}={value}"),
            system: System::new(),
            tree: ProcessTree::new(helpers_for_this_os()),
        };
        let processes = watcher.snapshot();
        watcher.tree.add_root(&processes, root);
        watcher
    }

    /// Reads the process list again and returns what is left of the game.
    pub fn poll(&mut self) -> Remaining {
        let processes = self.snapshot();
        self.tree.update(&processes)
    }

    /// The running processes (not zombies) as [`ProcessInfo`].
    fn snapshot(&mut self) -> Vec<ProcessInfo> {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_environ(UpdateKind::Always)
                .with_cmd(UpdateKind::Always),
        );
        let marker = OsStr::new(&self.marker);
        self.system
            .processes()
            .iter()
            .filter(|(_, p)| !matches!(p.status(), ProcessStatus::Zombie | ProcessStatus::Dead))
            .map(|(pid, p)| ProcessInfo {
                pid: pid.as_u32(),
                start_time: p.start_time(),
                parent: p.parent().map(Pid::as_u32),
                name: p.name().to_string_lossy().into_owned(),
                command: p.cmd().first().map(|first| last_part(first)),
                has_marker: p.environ().iter().any(|v| v == marker),
            })
            .collect()
    }
}

/// The last part of a path in either Unix or Windows form.
fn last_part(path: &OsStr) -> String {
    let path = path.to_string_lossy();
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

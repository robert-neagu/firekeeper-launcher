//! Telling when a game's whole process tree has exited.
//!
//! A process belongs to the game if it carries the launch's
//! [`LAUNCH_ID_ENV`](crate::LAUNCH_ID_ENV) value, or if its parent belongs
//! to the game. Processes are remembered by ID and start time, so a
//! process keeps belonging after its parent exits (it is then re-parented),
//! and a new process that happens to reuse an ID does not.
//!
//! Limits: the process list is polled, so a process that clears its
//! environment *and* whose parent exits before any poll sees that parent
//! is missed. Launchers that start the game and quit usually keep the
//! environment, so the marker still finds the game. Processes of other
//! users, whose environment cannot be read, are only found through their
//! parent.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

/// How often the process list is read by default.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// One process: its ID and when it started (seconds since the epoch).
type Key = (Pid, u64);

/// Follows one launch's process tree.
pub struct TreeWatcher {
    marker: String,
    system: System,
    /// Every process seen as part of the game.
    known: HashSet<Key>,
}

impl TreeWatcher {
    /// Follows the processes whose environment holds `name=value`, starting
    /// from the main process `root`.
    pub fn new(name: &str, value: &str, root: u32) -> Self {
        let mut watcher = Self {
            marker: format!("{name}={value}"),
            system: System::new(),
            known: HashSet::new(),
        };
        watcher.refresh();
        let root = Pid::from_u32(root);
        if let Some(process) = watcher.system.process(root) {
            watcher.known.insert((root, process.start_time()));
        }
        watcher
    }

    /// Reads the process list again and returns how many processes of the
    /// game are running.
    pub fn poll(&mut self) -> usize {
        self.refresh();
        let processes = self.system.processes();
        let alive = |pid: &Pid| {
            processes
                .get(pid)
                .is_some_and(|p| !matches!(p.status(), ProcessStatus::Zombie | ProcessStatus::Dead))
        };

        // Processes already known that are still the same process.
        let mut members: HashSet<Key> = self
            .known
            .iter()
            .filter(|(pid, start)| {
                alive(pid) && processes.get(pid).is_some_and(|p| p.start_time() == *start)
            })
            .copied()
            .collect();
        // Processes carrying the marker.
        for (pid, process) in processes {
            if alive(pid)
                && process
                    .environ()
                    .iter()
                    .any(|v| v == OsStr::new(&self.marker))
            {
                members.insert((*pid, process.start_time()));
            }
        }
        // Children of members, until nothing new is found.
        let mut children: HashMap<Pid, Vec<Key>> = HashMap::new();
        for (pid, process) in processes {
            if let Some(parent) = process.parent() {
                if alive(pid) {
                    children
                        .entry(parent)
                        .or_default()
                        .push((*pid, process.start_time()));
                }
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
        members.len()
    }

    fn refresh(&mut self) {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
        );
    }
}

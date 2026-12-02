//! Runners: start a game natively, through Proton or through Wine, and
//! report when its whole process tree has exited.
//!
//! Each runner implements [`firekeeper_core::Runner`] for one kind of
//! [`RunnerConfig`](firekeeper_core::RunnerConfig):
//!
//! - [`NativeRunner`] starts the executable directly.
//! - [`ProtonRunner`] runs `<proton>/proton run <exe>` with
//!   `STEAM_COMPAT_DATA_PATH` set to the game's compatibility data folder
//!   (Linux only).
//! - [`WineRunner`] runs `wine <exe>` with `WINEPREFIX` set (Linux only).
//!
//! **Exit detection.** Launchers often start the real game and quit, and
//! Wine keeps helper processes running. A game counts as exited only when
//! no process of its tree is left, apart from known Wine helpers
//! ([`tree::WINE_HELPERS`], Linux only) such as a lingering `wineserver`.
//! Every launch gets a unique
//! [`LAUNCH_ID_ENV`] value, which child processes inherit; a watcher thread
//! polls the process list and treats a process as part of the game if it
//! carries that value or descends from a process already seen in the tree
//! (tracked by process ID and start time, so a reused ID does not count).
//! This needs no `unsafe` and works the same on Linux and Windows. A process
//! that both clears its environment and is started by a process that had
//! already exited before a poll saw it can escape detection; see
//! [`tree`].

mod command;
mod runners;
pub mod tree;

pub use command::CommandPlan;
pub use runners::{NativeRunner, ProtonRunner, WineRunner};

/// The environment variable every launched process gets, with a value
/// unique to that launch. Used to find the game's processes.
pub const LAUNCH_ID_ENV: &str = "FIREKEEPER_LAUNCH_ID";

/// Whether a process with this ID is running.
pub fn process_exists(pid: u32) -> bool {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    system.process(pid).is_some()
}

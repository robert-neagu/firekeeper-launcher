//! The [`Runner`] extension point.

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::{Error, LaunchSpec, Result};

/// How a game ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameExit {
    /// Exit code of the main process, if the platform reports one.
    pub code: Option<i32>,
}

/// A game that has been started.
///
/// The runner sends exactly one value on the channel when the game's whole
/// process tree has exited.
#[derive(Debug)]
pub struct RunningGame {
    pid: Option<u32>,
    exit: oneshot::Receiver<Result<GameExit>>,
}

impl RunningGame {
    /// Builds a handle from the main process ID and an exit channel.
    pub fn new(pid: Option<u32>, exit: oneshot::Receiver<Result<GameExit>>) -> Self {
        Self { pid, exit }
    }

    /// Process ID of the main process, if known.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Waits until the game has really exited.
    pub async fn wait(self) -> Result<GameExit> {
        self.exit.await.map_err(|_| {
            Error::Unavailable("runner stopped before reporting that the game exited".into())
        })?
    }
}

/// Starts a game and reports when it has really exited.
pub trait Runner: Send + Sync {
    /// Stable ID, such as `native`, `proton` or `wine`.
    fn id(&self) -> &'static str;

    /// Starts the game described by `spec`.
    fn launch(&self, spec: &LaunchSpec) -> Result<RunningGame>;
}

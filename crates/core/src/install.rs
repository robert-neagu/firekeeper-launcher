//! Installs: one copy of a game on one device.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{DeviceId, GameId};

/// How a game's executable is run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunnerConfig {
    /// Run the executable directly.
    Native,
    /// Run a Windows executable through Proton.
    Proton {
        /// Folder of the Proton build to use.
        proton: PathBuf,
        /// Compatibility data folder (the one that contains `pfx`).
        prefix: PathBuf,
    },
    /// Run a Windows executable through Wine.
    Wine {
        /// Wine binary to use. `None` means `wine` from `PATH`.
        wine: Option<PathBuf>,
        /// The `WINEPREFIX` folder.
        prefix: PathBuf,
    },
}

/// Everything needed to start a game on one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchSpec {
    /// The program to start.
    pub executable: PathBuf,
    /// Command-line arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment variables.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Working directory. `None` means the executable's folder.
    pub working_dir: Option<PathBuf>,
    /// How to run the executable.
    pub runner: RunnerConfig,
}

/// One copy of a game on one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Install {
    /// The game this is a copy of.
    pub game: GameId,
    /// The device it is installed on.
    pub device: DeviceId,
    /// Install folder on this device. Resolves the `<root>` placeholder.
    pub root: PathBuf,
    /// How to start it.
    pub launch: LaunchSpec,
    /// The game file the emulator loads on this device. `None` for games
    /// that are not emulated.
    #[serde(default)]
    pub rom: Option<PathBuf>,
    /// Release tag, for catalog apps.
    pub version: Option<String>,
}

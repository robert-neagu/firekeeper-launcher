//! What to run for a [`LaunchSpec`]: worked out before anything starts, so
//! it can be checked in tests without launching anything.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use firekeeper_core::{Error, LaunchSpec, Result, RunnerConfig};

/// The program, arguments, environment and folder for one launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPlan {
    /// The program to start.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<OsString>,
    /// Environment variables set on top of Firekeeper's own environment:
    /// the runner's first, then the spec's own (which win).
    pub env: BTreeMap<String, OsString>,
    /// The folder it starts in.
    pub working_dir: PathBuf,
}

impl CommandPlan {
    /// The spec's executable run through `program` with `before` arguments
    /// first, such as `proton run <exe> <args>`.
    fn wrapped(
        spec: &LaunchSpec,
        program: PathBuf,
        before: &[&str],
        runner_env: BTreeMap<String, OsString>,
    ) -> Result<Self> {
        let mut args: Vec<OsString> = before.iter().map(OsString::from).collect();
        args.push(spec.executable.clone().into_os_string());
        args.extend(spec.args.iter().map(OsString::from));
        let mut env = runner_env;
        env.extend(
            spec.env
                .iter()
                .map(|(key, value)| (key.clone(), OsString::from(value))),
        );
        Ok(Self {
            program,
            args,
            env,
            working_dir: working_dir(spec)?,
        })
    }

    /// A native launch: the executable itself.
    pub fn native(spec: &LaunchSpec) -> Result<Self> {
        expect_kind(spec, "native", matches!(spec.runner, RunnerConfig::Native))?;
        Ok(Self {
            program: spec.executable.clone(),
            args: spec.args.iter().map(OsString::from).collect(),
            env: spec
                .env
                .iter()
                .map(|(key, value)| (key.clone(), OsString::from(value)))
                .collect(),
            working_dir: working_dir(spec)?,
        })
    }

    /// A Proton launch: `<proton>/proton run <exe> <args>`. Proton needs
    /// the compatibility data folder and the Steam folder.
    pub fn proton(spec: &LaunchSpec, steam_root: &Path) -> Result<Self> {
        let RunnerConfig::Proton { proton, prefix } = &spec.runner else {
            return Err(wrong_kind(spec, "proton"));
        };
        let env = BTreeMap::from([
            ("STEAM_COMPAT_DATA_PATH".to_owned(), prefix.clone().into()),
            (
                "STEAM_COMPAT_CLIENT_INSTALL_PATH".to_owned(),
                steam_root.as_os_str().to_owned(),
            ),
        ]);
        Self::wrapped(spec, proton.join("proton"), &["run"], env)
    }

    /// A Wine launch: `wine <exe> <args>` with `WINEPREFIX` set.
    pub fn wine(spec: &LaunchSpec) -> Result<Self> {
        let RunnerConfig::Wine { wine, prefix } = &spec.runner else {
            return Err(wrong_kind(spec, "wine"));
        };
        let program = wine.clone().unwrap_or_else(|| PathBuf::from("wine"));
        let env = BTreeMap::from([("WINEPREFIX".to_owned(), prefix.clone().into())]);
        Self::wrapped(spec, program, &[], env)
    }
}

/// The spec's working folder, or the executable's folder.
fn working_dir(spec: &LaunchSpec) -> Result<PathBuf> {
    if let Some(dir) = &spec.working_dir {
        return Ok(dir.clone());
    }
    match spec.executable.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Ok(parent.to_path_buf()),
        _ => Err(Error::InvalidData(format!(
            "{} has no folder; give the full path or a working folder",
            spec.executable.display()
        ))),
    }
}

fn expect_kind(spec: &LaunchSpec, runner: &str, ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(wrong_kind(spec, runner))
    }
}

fn wrong_kind(spec: &LaunchSpec, runner: &str) -> Error {
    let kind = match spec.runner {
        RunnerConfig::Native => "native",
        RunnerConfig::Proton { .. } => "Proton",
        RunnerConfig::Wine { .. } => "Wine",
    };
    Error::InvalidData(format!(
        "the {runner} runner was given a {kind} game ({})",
        spec.executable.display()
    ))
}

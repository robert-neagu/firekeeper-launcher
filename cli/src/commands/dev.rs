//! `firekeeper dev …`: developer tools. Hidden from `--help`.
//!
//! `dev sandbox-cycle` tests a real game's saves without writing to them:
//! it copies the save folders into a sandbox, then runs the whole
//! add / set / backup / change / backup / restore / undo / prune cycle with
//! `firekeeper` itself, pointed at the copies and at a config, library and
//! storage inside the sandbox. The original folders are only read, and are
//! checked byte for byte at the end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::Args;
use firekeeper_core::Timestamp;

use crate::app::human_size;

/// Copies larger than this need `--allow-large`.
const LARGE_BYTES: u64 = 500 * 1024 * 1024;
const MARKER: &str = "firekeeper-sandbox-marker.txt";

/// Arguments of `dev sandbox-cycle`.
#[derive(Debug, Args)]
pub struct SandboxArgs {
    /// The game's save folders or files. They are only read.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// The game's title (default: the first folder's name).
    #[arg(long)]
    title: Option<String>,
    /// Also look the title up in the Ludusavi manifest and preview what it
    /// finds (read-only; downloads the manifest into the sandbox).
    #[arg(long)]
    detect: bool,
    /// Where to create the sandbox (default: the system temp folder).
    #[arg(long, value_name = "DIR")]
    sandbox: Option<PathBuf>,
    /// Keep the sandbox afterwards (it is always kept when a step fails).
    #[arg(long)]
    keep: bool,
    /// Allow copying more than 500 MiB.
    #[arg(long)]
    allow_large: bool,
}

/// A file tree: relative path (with `/`) → BLAKE3 hash of the contents.
type Tree = BTreeMap<String, String>;

/// `dev sandbox-cycle`.
pub fn sandbox_cycle(args: SandboxArgs) -> Result<()> {
    let sources = args
        .paths
        .iter()
        .map(|p| std::path::absolute(p).with_context(|| format!("invalid path {}", p.display())))
        .collect::<Result<Vec<_>>>()?;
    for source in &sources {
        anyhow::ensure!(source.exists(), "{} does not exist", source.display());
    }
    let title = match &args.title {
        Some(t) => t.clone(),
        None => sources[0]
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Sandbox game")
            .to_owned(),
    };

    let parent = match &args.sandbox {
        Some(dir) => dir.clone(),
        None => std::env::temp_dir(),
    };
    let sandbox = parent.join(format!(
        "firekeeper-sandbox-{}",
        Timestamp::now().unix_nanos()
    ));
    let home = sandbox.join("home");
    let copies_dir = sandbox.join("saves");
    std::fs::create_dir_all(&copies_dir)
        .with_context(|| format!("cannot create {}", copies_dir.display()))?;
    println!("Sandbox: {}", sandbox.display());

    // Copy, and remember the originals.
    let originals: Vec<Tree> = sources.iter().map(|s| tree(s)).collect::<Result<_>>()?;
    let mut copies = Vec::new();
    let mut total = 0;
    for (i, source) in sources.iter().enumerate() {
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("save");
        let copy = copies_dir.join(format!("{i}-{name}"));
        let (bytes, skipped) = copy_tree(source, &copy)?;
        total += bytes;
        for link in skipped {
            println!("  note: symlink not copied: {}", link.display());
        }
        if total > LARGE_BYTES && !args.allow_large {
            bail!(
                "the save folders are larger than {}; this usually means game data. \
                 Add --allow-large to copy anyway (sandbox kept at {})",
                human_size(LARGE_BYTES),
                sandbox.display()
            );
        }
        copies.push(copy);
    }
    println!(
        "Copied {} into the sandbox. The originals are never written to.",
        human_size(total)
    );

    let mut run = Runner::new(&home);
    let copy_args: Vec<String> = copies.iter().map(|c| c.display().to_string()).collect();
    // Store bookkeeping files (`steam_autocloud.vdf`) are copied but never
    // backed up, so the preview does not count them.
    let file_count: usize = copies
        .iter()
        .map(|c| {
            tree(c).map(|t| {
                t.keys()
                    .filter(|rel| {
                        let name = rel.rsplit('/').next().unwrap_or_default();
                        !firekeeper_saves::snapshot::is_store_metadata(name)
                    })
                    .count()
            })
        })
        .sum::<Result<_>>()?;

    run.step("add the game", &["game", "add", &title], |_| Ok(()));
    if args.detect {
        run.step(
            "look the title up in the manifest",
            &["saves", "detect", &title],
            |_| Ok(()),
        );
        run.step(
            "preview what the manifest finds (read-only, real paths)",
            &["saves", "preview", &title],
            |_| Ok(()),
        );
    }
    let mut set = vec!["saves", "set", &title];
    set.extend(copy_args.iter().map(String::as_str));
    if args.detect {
        set.push("--replace");
    }
    run.step(
        "point the save locations at the sandbox copies",
        &set,
        |_| Ok(()),
    );
    run.step("preview the copies", &["saves", "preview", &title], |out| {
        let expected = format!("{file_count} file(s)");
        anyhow::ensure!(out.contains(&expected), "expected {expected}");
        Ok(())
    });

    let v1 = run.step("back up (version 1)", &["backup", &title], version_of);
    let state_v1 = trees(&copies)?;
    change(&copies[0])?;
    let state_v2 = trees(&copies)?;
    let v2 = run.step(
        "back up after a change (version 2)",
        &["backup", &title],
        version_of,
    );
    run.step("history shows both versions", &["history", &title], |out| {
        for v in [&v1, &v2].into_iter().flatten() {
            anyhow::ensure!(out.contains(v.as_str()), "version {v} missing");
        }
        Ok(())
    });

    let mut recovery = None;
    if let Some(v1) = &v1 {
        recovery = run.step(
            "restore version 1",
            &["restore", &title, v1, "--yes"],
            |out| {
                Ok(out
                    .split("Undo with `firekeeper undo ")
                    .nth(1)
                    .and_then(|rest| rest.split('`').next())
                    .map(str::to_owned))
            },
        );
        run.check("files match version 1 byte for byte", || {
            same(&trees(&copies)?, &state_v1)
        });
    }
    if let Some(Some(recovery)) = &recovery {
        run.step("undo the restore", &["undo", recovery], |_| Ok(()));
        run.check("files match version 2 again", || {
            same(&trees(&copies)?, &state_v2)
        });
    }
    run.step("prune (dry run)", &["prune", &title, "--dry-run"], |_| {
        Ok(())
    });
    run.step("prune", &["prune", &title], |_| Ok(()));
    run.step("history after pruning", &["history", &title], |out| {
        for v in [&v1, &v2].into_iter().flatten() {
            anyhow::ensure!(out.contains(v.as_str()), "version {v} was pruned");
        }
        Ok(())
    });
    run.check("the original save folders are unchanged", || {
        for (source, original) in sources.iter().zip(&originals) {
            same(&tree(source)?, original)?;
        }
        Ok(())
    });

    println!();
    if run.failures == 0 {
        println!("All {} steps passed.", run.steps);
        if args.keep {
            println!("Sandbox kept at {}", sandbox.display());
        } else {
            std::fs::remove_dir_all(&sandbox)
                .with_context(|| format!("cannot remove {}", sandbox.display()))?;
        }
        Ok(())
    } else {
        println!("Sandbox kept for inspection at {}", sandbox.display());
        bail!("{} of {} steps failed", run.failures, run.steps)
    }
}

/// Runs `firekeeper` (this same binary) against the sandbox home.
struct Runner {
    home: PathBuf,
    steps: usize,
    failures: usize,
}

impl Runner {
    fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            steps: 0,
            failures: 0,
        }
    }

    /// Runs one command and checks its output; returns what `check` returns,
    /// or `None` if the step failed.
    fn step<T>(
        &mut self,
        what: &str,
        args: &[&str],
        check: impl FnOnce(&str) -> Result<T>,
    ) -> Option<T> {
        self.steps += 1;
        let result = self.run(args).and_then(|out| check(&out).map(|v| (v, out)));
        match result {
            Ok((value, _)) => {
                println!("  PASS  {what}");
                Some(value)
            }
            Err(err) => {
                self.failures += 1;
                println!("  FAIL  {what}: {err:#}");
                None
            }
        }
    }

    /// A check that runs no command.
    fn check(&mut self, what: &str, check: impl FnOnce() -> Result<()>) {
        self.steps += 1;
        match check() {
            Ok(()) => println!("  PASS  {what}"),
            Err(err) => {
                self.failures += 1;
                println!("  FAIL  {what}: {err:#}");
            }
        }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let exe = std::env::current_exe().context("cannot find the firekeeper binary")?;
        let output = Command::new(exe)
            .arg("--home")
            .arg(&self.home)
            .args(args)
            .output()
            .context("cannot run firekeeper")?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            Ok(stdout)
        } else {
            bail!(
                "`firekeeper {}` failed: {}{}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim(),
                if stdout.is_empty() {
                    String::new()
                } else {
                    format!("\n{stdout}")
                }
            )
        }
    }
}

fn version_of(out: &str) -> Result<String> {
    out.split("Backed up as version ")
        .nth(1)
        .map(|rest| rest.trim().trim_end_matches('.').to_owned())
        .context("no version in the output")
}

/// Makes a visible change to a copy: a marker file in a folder, or a line
/// appended to a single file.
fn change(copy: &Path) -> Result<()> {
    if copy.is_dir() {
        std::fs::write(
            copy.join(MARKER),
            "changed by firekeeper dev sandbox-cycle\n",
        )?;
    } else {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(copy)?;
        file.write_all(b"\nchanged by firekeeper dev sandbox-cycle\n")?;
    }
    Ok(())
}

/// Copies `from` (a file or folder) to `to`, skipping symlinks. Returns the
/// bytes copied and the symlinks skipped.
fn copy_tree(from: &Path, to: &Path) -> Result<(u64, Vec<PathBuf>)> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Ok((0, vec![from.to_path_buf()]));
    }
    if meta.is_file() {
        let bytes =
            std::fs::copy(from, to).with_context(|| format!("cannot copy {}", from.display()))?;
        return Ok((bytes, Vec::new()));
    }
    std::fs::create_dir_all(to)?;
    let mut total = 0;
    let mut skipped = Vec::new();
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (bytes, links) = copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        total += bytes;
        skipped.extend(links);
    }
    Ok((total, skipped))
}

/// Every regular file under `root` (or `root` itself), hashed. Symlinks are
/// left out, as the copy leaves them out.
fn tree(root: &Path) -> Result<Tree> {
    let mut out = Tree::new();
    let meta = std::fs::symlink_metadata(root)
        .with_context(|| format!("cannot read {}", root.display()))?;
    if meta.is_file() {
        out.insert(String::new(), hash(root)?);
        return Ok(out);
    }
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if kind.is_dir() {
                stack.push((entry.path(), rel));
            } else if kind.is_file() {
                out.insert(rel, hash(&entry.path())?);
            }
        }
    }
    Ok(out)
}

fn trees(roots: &[PathBuf]) -> Result<Vec<Tree>> {
    roots.iter().map(|r| tree(r)).collect()
}

fn hash(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// Fails with the first difference between two sets of trees.
fn same<T: std::fmt::Debug + PartialEq>(got: &T, want: &T) -> Result<()> {
    if got == want {
        Ok(())
    } else {
        bail!("contents differ:\n  got  {got:?}\n  want {want:?}")
    }
}

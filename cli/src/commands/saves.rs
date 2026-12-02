//! `firekeeper saves …`

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use firekeeper_core::{Glob, SaveSpec, Timestamp};
use firekeeper_saves::manifest::cache::{MANIFEST_URL, ManifestCache, RefreshOutcome};
use firekeeper_saves::manifest::{Candidate, Manifest, ManifestMatch};
use firekeeper_saves::manual::spec_from_selection;
use firekeeper_saves::snapshot::{ScanOptions, SkipReason, scan};

use crate::app::{App, absolute, human_size, path_context};
use crate::prompt;

/// `saves detect`.
pub async fn detect(
    app: &mut App,
    query: &str,
    pick: Option<usize>,
    replace: bool,
    offline: bool,
) -> Result<()> {
    let game = app.library.find(query)?;
    if game.game.save_spec.is_some() && !replace {
        bail!(
            "{:?} already has save locations; add --replace to replace them",
            game.game.title
        );
    }
    let title = game.game.title.clone();
    let manifest = load_manifest(app, offline).await?;

    let (name, exact) = match manifest.lookup(&title) {
        ManifestMatch::Exact { name } => (name, true),
        ManifestMatch::NoMatch => {
            bail!("{title:?} is not in the manifest; choose folders with `firekeeper saves set`")
        }
        ManifestMatch::Fuzzy { candidates } => {
            println!(
                "No exact match for {title:?}. These names are only similar and may be \
                 different games:"
            );
            for (i, c) in candidates.iter().enumerate() {
                println!("  {}. {} ({:.0}% similar)", i + 1, c.name, c.score * 100.0);
            }
            (choose(&candidates, pick)?, false)
        }
    };
    let Some(spec) = manifest.save_spec(&name) else {
        bail!("the manifest knows {name:?} but lists no save locations Firekeeper can use");
    };
    if !exact {
        if pick.is_some() {
            println!(
                "Note: {name:?} is not an exact match for {title:?}. \
                 Check `firekeeper saves preview` before backing up."
            );
        } else {
            println!("Save locations of {name:?}:");
            for template in &spec.paths {
                println!("  {template}");
            }
            if !prompt::confirm(&format!("Use these for {title:?}?"))? {
                bail!("cancelled; nothing was changed ({PICK_HINT})");
            }
        }
    }
    println!("Using the manifest entry {name:?}.");
    store_spec(app, query, spec)
}

/// How to choose a candidate without being asked.
const PICK_HINT: &str = "to choose without a prompt, use --pick N";

/// Picks a fuzzy candidate: `--pick`, else asks on a terminal. With one
/// candidate there is nothing to pick; the caller still asks to confirm.
fn choose(candidates: &[Candidate], pick: Option<usize>) -> Result<String> {
    let choice = match pick {
        Some(n) => n,
        None if !std::io::stdin().is_terminal() => bail!("choose one with --pick N"),
        None if candidates.len() == 1 => 1,
        None => prompt::ask_number(candidates.len(), PICK_HINT)?,
    };
    match candidates.get(choice.wrapping_sub(1)) {
        Some(c) => Ok(c.name.clone()),
        None => bail!("--pick must be between 1 and {}", candidates.len()),
    }
}

/// Loads the manifest, downloading it first if the cache is missing or a
/// week old (unless `offline`).
async fn load_manifest(app: &App, offline: bool) -> Result<Manifest> {
    let cache = ManifestCache::new(app.locations.cache_dir.join("manifest"));
    if !offline && cache.is_stale(Timestamp::now())? {
        println!("Downloading the Ludusavi manifest…");
        let client = reqwest::Client::builder()
            .user_agent(concat!("firekeeper/", env!("CARGO_PKG_VERSION")))
            .build()?;
        match cache.refresh(&client, MANIFEST_URL).await {
            Ok(RefreshOutcome::Updated(manifest)) => return Ok(manifest),
            Ok(RefreshOutcome::NotModified) => {}
            Err(err) => eprintln!("warning: {err}; using the cached copy if there is one"),
        }
    }
    cache.load()?.context(if offline {
        "no cached manifest; run without --offline once"
    } else {
        "the manifest could not be downloaded and there is no cached copy"
    })
}

/// `saves set`.
pub fn set(
    app: &mut App,
    query: &str,
    paths: &[PathBuf],
    include: Vec<String>,
    exclude: Vec<String>,
    replace: bool,
) -> Result<()> {
    let game = app.library.find(query)?;
    if game.game.save_spec.is_some() && !replace {
        bail!(
            "{:?} already has save locations; add --replace to replace them",
            game.game.title
        );
    }
    let ctx = path_context(game)?;
    let paths = paths
        .iter()
        .map(|p| absolute(p))
        .collect::<Result<Vec<_>>>()?;
    let include: Vec<Glob> = include.into_iter().map(Glob::new).collect();
    let exclude: Vec<Glob> = exclude.into_iter().map(Glob::new).collect();
    let spec = spec_from_selection(&paths, &include, &exclude, &ctx)?;
    store_spec(app, query, spec)
}

fn store_spec(app: &mut App, query: &str, spec: SaveSpec) -> Result<()> {
    let game = app.library.find_mut(query)?;
    let ctx = path_context(game)?;
    let resolved = spec.resolve_paths(&ctx);
    println!("Save locations for {:?}:", game.game.title);
    for template in &spec.paths {
        println!("  {template}");
    }
    for glob in &spec.include {
        println!("  include {}", glob.as_str());
    }
    for glob in &spec.exclude {
        println!("  exclude {}", glob.as_str());
    }
    if !resolved.not_applicable.is_empty() {
        println!("{}", not_applicable_line(resolved.not_applicable.len()));
    }
    game.game.save_spec = Some(spec);
    app.library.save()?;
    println!("Saved. Check the files with `firekeeper saves preview`.");
    Ok(())
}

/// The line under the save locations saying how many do not apply here.
fn not_applicable_line(count: usize) -> String {
    let verb = if count == 1 { "does" } else { "do" };
    format!("{count} of them {verb} not apply on this device (another OS or no install folder).")
}

/// How many files excluded by a pattern `saves preview` lists by name.
const MAX_EXCLUDED_SHOWN: usize = 20;

/// `saves preview`.
pub fn preview(app: &App, query: &str) -> Result<()> {
    let game = app.library.find(query)?;
    let Some(spec) = &game.game.save_spec else {
        bail!("{:?} has no save locations yet", game.game.title);
    };
    let ctx = path_context(game)?;
    let report = scan(spec, &ctx, &ScanOptions::default())?;
    if report.snapshot.files.is_empty() {
        println!("No save files found.");
    }
    for (file, disk) in report.snapshot.files.iter().zip(&report.disk_paths) {
        println!("  {:>10}  {}", human_size(file.size), disk.display());
    }
    println!(
        "{} file(s), {} in total.",
        report.snapshot.files.len(),
        human_size(report.snapshot.total_size)
    );
    let mut excluded_shown = 0;
    let mut excluded_hidden = 0;
    for skipped in &report.skipped {
        if skipped.reason == SkipReason::Excluded {
            if excluded_shown == MAX_EXCLUDED_SHOWN {
                excluded_hidden += 1;
                continue;
            }
            excluded_shown += 1;
        }
        let why = match &skipped.reason {
            SkipReason::NotApplicable => "does not apply on this device".to_owned(),
            SkipReason::Missing => "not found".to_owned(),
            SkipReason::Symlink => "symlink, not followed".to_owned(),
            SkipReason::FirekeeperTemp => {
                "leftover from an interrupted restore; never synced, the next restore removes it"
                    .to_owned()
            }
            SkipReason::StoreMetadata => {
                "game store bookkeeping (Steam Cloud), not a save; never synced".to_owned()
            }
            SkipReason::Excluded => "excluded by pattern".to_owned(),
            SkipReason::InvalidTemplate(err) => format!("invalid: {err}"),
            SkipReason::InvalidGlob(err) => format!("invalid pattern: {err}"),
        };
        let place = skipped
            .path
            .as_ref()
            .map_or_else(|| skipped.template.to_string(), |p| p.display().to_string());
        println!("  skipped {place}: {why}");
    }
    if excluded_hidden > 0 {
        println!("  … and {excluded_hidden} more file(s) excluded by pattern");
    }
    if report.too_large {
        println!(
            "warning: this is more than {}; the save locations may include game data",
            human_size(firekeeper_saves::snapshot::LARGE_SPEC_BYTES)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::not_applicable_line;

    #[test]
    fn not_applicable_line_agrees_with_its_count() {
        assert!(not_applicable_line(1).starts_with("1 of them does not apply"));
        assert!(not_applicable_line(2).starts_with("2 of them do not apply"));
    }
}

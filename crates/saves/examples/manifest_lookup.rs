//! Downloads the real Ludusavi manifest and looks a title up.
//!
//! This is the manual check for step 1.2; tests never use the network.
//!
//! ```sh
//! cargo run --release -p firekeeper-saves --example manifest_lookup -- "Celeste"
//! ```
//!
//! The manifest is cached in the system temp folder, not the app's cache.

use std::time::Instant;

use firekeeper_core::{DeviceDirs, PathContext, RunnerConfig};
use firekeeper_saves::manifest::ManifestMatch;
use firekeeper_saves::manifest::cache::{MANIFEST_URL, ManifestCache, RefreshOutcome};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let title = std::env::args().nth(1).unwrap_or_else(|| "Celeste".into());
    let cache = ManifestCache::new(std::env::temp_dir().join("firekeeper-manifest-example"));
    println!("cache: {}", cache.dir().display());

    let started = Instant::now();
    let client = reqwest::Client::builder()
        .user_agent("firekeeper-launcher")
        .build()?;
    let manifest = match cache.refresh(&client, MANIFEST_URL).await? {
        RefreshOutcome::Updated(manifest) => {
            println!("downloaded and parsed in {:.1?}", started.elapsed());
            manifest
        }
        RefreshOutcome::NotModified => {
            println!(
                "server says the cache is current ({:.1?})",
                started.elapsed()
            );
            let parse = Instant::now();
            let manifest = cache.load()?.ok_or("cache is empty")?;
            println!("parsed cache in {:.1?}", parse.elapsed());
            manifest
        }
    };
    println!("{} games in the manifest\n", manifest.len());

    let lookup = Instant::now();
    let result = manifest.lookup(&title);
    println!("lookup of {title:?} took {:.1?}", lookup.elapsed());
    let name = match result {
        ManifestMatch::Exact { name } => name,
        ManifestMatch::Fuzzy { candidates } => {
            println!("no exact match; candidates:");
            for c in candidates {
                println!("  {:.3}  {}", c.score, c.name);
            }
            return Ok(());
        }
        ManifestMatch::NoMatch => {
            println!("no match");
            return Ok(());
        }
    };
    println!("exact match: {name}");
    let Some(spec) = manifest.save_spec(&name) else {
        println!("no usable save locations");
        return Ok(());
    };
    for path in &spec.paths {
        println!("  path      {path}");
    }
    for key in &spec.registry {
        println!("  registry  {}", key.as_str());
    }

    let dirs = DeviceDirs::detect()?;
    let ctx = PathContext::for_game(&dirs, None, &RunnerConfig::Native);
    let resolved = spec.resolve_paths(&ctx);
    println!("\non this device (native, no install folder):");
    for path in &resolved.paths {
        println!("  {}", path.display());
    }
    for template in &resolved.not_applicable {
        println!("  (does not apply here) {template}");
    }
    Ok(())
}

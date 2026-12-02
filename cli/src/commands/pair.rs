//! `firekeeper pair`: connect this device to a Firekeeper server.

use anyhow::{Context, Result, bail};
use firekeeper_core::Os;
use firekeeper_storage_server::pair as pair_device;

use crate::app::App;
use crate::config::{ConfigUpdate, point_at_server};
use crate::tokens::token_store;

/// `pair <url> <code>`.
pub async fn pair(
    app: &mut App,
    url: &str,
    code: &str,
    name: Option<String>,
    dry_run: bool,
) -> Result<()> {
    let url = normalise_url(url)?;
    let code = code.trim();
    if code.is_empty() {
        bail!("the pairing code is empty");
    }
    let name = name.unwrap_or_else(device_name);
    let config_file = app.locations.config_file.clone();

    if dry_run {
        check_reachable(&url).await?;
        println!("{url} is reachable.");
        println!("Would pair this device as {name:?} with code {code}, store its token");
        println!("in the OS keychain, and make config.toml use this server:");
        match point_at_server(&config_file, &url, true)? {
            ConfigUpdate::Unchanged => println!("  (config.toml already uses it)"),
            ConfigUpdate::Written => println!("  writes [storage] to {}", config_file.display()),
            ConfigUpdate::ByHand(section) => print_by_hand(&config_file, &section),
        }
        println!("Dry run: the code was not used and nothing was changed.");
        return Ok(());
    }

    let pairing = pair_device(&url, code, &name, Os::current())
        .await
        .with_context(|| format!("pairing with {url} failed"))?;
    token_store()
        .save(&url, &pairing.token)
        .context("paired, but the device token could not be stored; pair again")?;
    app.library.set_device(pairing.device_id);
    app.library.save()?;
    println!("Paired as {name:?}. The device token is in the OS keychain.");
    match point_at_server(&config_file, &url, false)? {
        ConfigUpdate::Unchanged => {}
        ConfigUpdate::Written => println!("config.toml now uses {url}."),
        ConfigUpdate::ByHand(section) => print_by_hand(&config_file, &section),
    }
    Ok(())
}

fn print_by_hand(config_file: &std::path::Path, section: &str) {
    println!(
        "{} has its own [storage] section, which is left as it is. Set it to:",
        config_file.display()
    );
    for line in section.lines() {
        println!("  {line}");
    }
}

/// Checks the address and drops a trailing `/`.
fn normalise_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(url).with_context(|| format!("{url:?} is not a URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        bail!("{url:?} is not an http:// or https:// address");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("{url:?} has a query or fragment; give only the server's address");
    }
    Ok(url.to_owned())
}

/// Asks the server's health endpoint, which needs no token.
async fn check_reachable(url: &str) -> Result<()> {
    let response = reqwest::Client::new()
        .get(format!("{url}/api/v1/health"))
        .send()
        .await
        .with_context(|| format!("cannot reach {url}"))?;
    if !response.status().is_success() {
        bail!("{url} answered {} to a health check", response.status());
    }
    Ok(())
}

/// A name for this device on the server's device list.
fn device_name() -> String {
    ["HOSTNAME", "COMPUTERNAME"]
        .iter()
        .filter_map(|var| std::env::var(var).ok())
        .chain(std::fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_owned())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "Firekeeper device".to_owned())
}

#[cfg(test)]
mod tests {
    use super::normalise_url;

    #[test]
    fn urls_are_checked_and_trimmed() {
        assert_eq!(
            normalise_url("https://saves.example.com/").unwrap(),
            "https://saves.example.com"
        );
        assert_eq!(
            normalise_url(" http://127.0.0.1:8080 ").unwrap(),
            "http://127.0.0.1:8080"
        );
        for bad in ["saves.example.com", "ftp://x", "https://x/?a=1", ""] {
            assert!(normalise_url(bad).is_err(), "{bad:?}");
        }
    }
}

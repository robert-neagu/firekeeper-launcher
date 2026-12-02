//! `firekeeper pair`: connect this device to a Firekeeper server.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use firekeeper_core::Os;
use firekeeper_storage_server::pair as pair_device;

use crate::app::App;
use crate::config::{ConfigUpdate, point_at_server};
use crate::tokens::TokenPlace;

/// Options for `pair`.
pub struct PairOptions {
    /// The device's name on the server.
    pub name: Option<String>,
    /// Keep the token in this file instead of the OS keychain.
    pub token_file: Option<PathBuf>,
    /// Allow plain `http://` to a host that is not this computer.
    pub insecure: bool,
    /// Only check the server and show what would change.
    pub dry_run: bool,
}

/// `pair <url> <code>`.
pub async fn pair(app: &mut App, url: &str, code: &str, options: PairOptions) -> Result<()> {
    let url = normalise_url(url)?;
    check_transport(&url, options.insecure)?;
    let code = code.trim();
    if code.is_empty() {
        bail!("the pairing code is empty");
    }
    let name = options.name.unwrap_or_else(device_name);
    let config_file = app.locations.config_file.clone();
    let token_file = match options.token_file {
        Some(path) => Some(crate::app::absolute(&path)?),
        None => app.config.token_file()?.map(Path::to_owned),
    };
    let place = TokenPlace::choose(token_file.as_deref());
    place.announce();

    if options.dry_run {
        check_reachable(&url).await?;
        println!("{url} is reachable.");
        println!("Would pair this device as {name:?} with code {code}, store its token");
        println!(
            "in {}, and make config.toml use this server:",
            place.describe()
        );
        match point_at_server(&config_file, &url, token_file.as_deref(), true)? {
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
    place
        .store()
        .save(&url, &pairing.token)
        .context("paired, but the device token could not be stored; pair again")?;
    app.library.set_device(pairing.device_id);
    app.library.save()?;
    println!(
        "Paired as {name:?}. The device token is in {}.",
        place.describe()
    );
    match point_at_server(&config_file, &url, token_file.as_deref(), false)? {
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

/// Plain `http://` only to this computer, or with `--insecure`: the
/// pairing code and the device token would otherwise cross the network
/// unencrypted. The server applies the same rule (`--insecure-local`).
fn check_transport(url: &str, insecure: bool) -> Result<()> {
    let parsed = reqwest::Url::parse(url).with_context(|| format!("{url:?} is not a URL"))?;
    if parsed.scheme() == "https" || is_loopback(&parsed) {
        return Ok(());
    }
    if !insecure {
        bail!(
            "{url} uses plain http://, so the pairing code and this device's token would \
             cross the network unencrypted. Use the server's https:// address, or pass \
             --insecure if you trust every network between here and the server"
        );
    }
    eprintln!(
        "Warning: --insecure: pairing over plain http://. The pairing code and this \
         device's token are sent unencrypted, and anyone who can read the traffic can \
         use the token. The server must also run with --insecure-local."
    );
    Ok(())
}

/// Whether the URL's host is this computer: `localhost`, 127.0.0.0/8 or `::1`.
fn is_loopback(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    }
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
    use super::{check_transport, normalise_url};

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

    #[test]
    fn plain_http_only_to_this_computer_unless_insecure() {
        for ok in [
            "https://saves.example.com",
            "http://127.0.0.1:8080",
            "http://127.1.2.3",
            "http://localhost:8080",
            "http://LocalHost",
            "http://[::1]:8080",
        ] {
            assert!(check_transport(ok, false).is_ok(), "{ok}");
        }
        for remote in [
            "http://saves.example.com",
            "http://192.168.1.20:8080",
            "http://localhost.example.com",
            "http://[::2]",
        ] {
            let err = check_transport(remote, false).unwrap_err().to_string();
            assert!(err.contains("--insecure"), "{remote}: {err}");
            assert!(check_transport(remote, true).is_ok(), "{remote}");
        }
    }
}

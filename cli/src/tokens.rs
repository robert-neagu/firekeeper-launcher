//! Where the CLI keeps device tokens.
//!
//! Normally the OS keychain ([`KeyringTokenStore`]). Devices without a
//! usable keychain (a Steam Deck in Game Mode, for example) can set
//! `[storage] token_file` in `config.toml` instead: a JSON file holding the
//! token in plain text, readable by its owner only on Unix (mode 0600).
//!
//! Tests set `FIREKEEPER_TOKEN_FILE` to a file in their temp folder, so no
//! test ever touches the real keychain. `token_file` in `config.toml` wins
//! over that variable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use firekeeper_storage_server::{KeyringTokenStore, TokenError, TokenStore};

/// The environment variable tests use to switch to a token file.
pub const TOKEN_FILE_ENV: &str = "FIREKEEPER_TOKEN_FILE";

/// Where a device token is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenPlace {
    /// The OS keychain.
    Keychain,
    /// A file chosen in `config.toml` (or with `pair --token-file`).
    ConfiguredFile(PathBuf),
    /// A file from [`TOKEN_FILE_ENV`] (tests).
    TestFile(PathBuf),
}

impl TokenPlace {
    /// The place to use: `configured` (from `config.toml`), else the file
    /// from [`TOKEN_FILE_ENV`], else the keychain.
    pub fn choose(configured: Option<&Path>) -> Self {
        if let Some(path) = configured {
            return Self::ConfiguredFile(path.to_owned());
        }
        match std::env::var_os(TOKEN_FILE_ENV) {
            Some(path) if !path.is_empty() => Self::TestFile(PathBuf::from(path)),
            _ => Self::Keychain,
        }
    }

    /// The store for this place.
    pub fn store(&self) -> Box<dyn TokenStore> {
        match self {
            Self::Keychain => Box::new(KeyringTokenStore::new()),
            Self::ConfiguredFile(path) | Self::TestFile(path) => {
                Box::new(FileTokenStore { path: path.clone() })
            }
        }
    }

    /// Prints a note on stderr (once per run) when the token is not in the
    /// keychain because the user chose a file.
    pub fn announce(&self) {
        static ANNOUNCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Self::ConfiguredFile(path) = self {
            if ANNOUNCED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            eprintln!(
                "Note: the device token is kept in {} ([storage] token_file), not in the OS keychain.",
                path.display()
            );
        }
    }

    /// Where the token is, for messages.
    pub fn describe(&self) -> String {
        match self {
            Self::Keychain => "the OS keychain".to_owned(),
            Self::ConfiguredFile(path) | Self::TestFile(path) => path.display().to_string(),
        }
    }
}

/// Tokens in a JSON file: server URL → token.
struct FileTokenStore {
    path: PathBuf,
}

impl FileTokenStore {
    fn read(&self) -> Result<BTreeMap<String, String>, TokenError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                self.warn_if_shared();
                serde_json::from_slice(&bytes).map_err(|e| self.error(e))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(self.error(err)),
        }
    }

    /// Writes the whole file: first to a temporary file next to it, created
    /// owner-only, then renamed over the old one, so an interrupted write
    /// never leaves half a file and the token is never readable by others.
    fn write(&self, tokens: &BTreeMap<String, String>) -> Result<(), TokenError> {
        use std::io::Write;
        let json = serde_json::to_vec_pretty(tokens).map_err(|e| self.error(e))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| self.error(e))?;
        }
        let mut temp_name = self.path.as_os_str().to_owned();
        temp_name.push(".tmp");
        let temp = PathBuf::from(temp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp).map_err(|e| self.error(e))?;
        // `mode` only applies when the file is created; an old leftover
        // temporary file gets the right permissions here.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| self.error(e))?;
        }
        file.write_all(&json).map_err(|e| self.error(e))?;
        file.sync_all().map_err(|e| self.error(e))?;
        drop(file);
        std::fs::rename(&temp, &self.path).map_err(|e| self.error(e))
    }

    /// Warns when other users can read the file.
    fn warn_if_shared(&self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shared = std::fs::metadata(&self.path)
                .map(|meta| meta.permissions().mode() & 0o077 != 0)
                .unwrap_or(false);
            if shared {
                eprintln!(
                    "Warning: {} can be read by other users; run `chmod 600 {}`.",
                    self.path.display(),
                    self.path.display()
                );
            }
        }
    }

    fn error(&self, err: impl std::fmt::Display) -> TokenError {
        TokenError::new(format!("token file {}: {err}", self.path.display()))
    }
}

impl TokenStore for FileTokenStore {
    fn load(&self, server: &str) -> Result<Option<String>, TokenError> {
        Ok(self.read()?.get(server).cloned())
    }

    fn save(&self, server: &str, token: &str) -> Result<(), TokenError> {
        let mut tokens = self.read()?;
        tokens.insert(server.to_owned(), token.to_owned());
        self.write(&tokens)
    }

    fn delete(&self, server: &str) -> Result<(), TokenError> {
        let mut tokens = self.read()?;
        if tokens.remove(server).is_some() {
            self.write(&tokens)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_file_wins_over_the_test_variable() {
        let place = TokenPlace::choose(Some(Path::new("/x/tokens.json")));
        assert_eq!(
            place,
            TokenPlace::ConfiguredFile(PathBuf::from("/x/tokens.json"))
        );
    }

    #[test]
    fn file_store_round_trips_and_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("tokens.json");
        let store = TokenPlace::ConfiguredFile(path.clone()).store();
        assert_eq!(store.load("https://a").unwrap(), None);
        store.save("https://a", "t1").unwrap();
        store.save("https://b", "t2").unwrap();
        assert_eq!(store.load("https://a").unwrap().as_deref(), Some("t1"));
        store.delete("https://a").unwrap();
        assert_eq!(store.load("https://a").unwrap(), None);
        assert_eq!(store.load("https://b").unwrap().as_deref(), Some("t2"));
        assert!(!dir.path().join("sub").join("tokens.json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn rewriting_tightens_a_loosened_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tokens.json");
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        TokenPlace::ConfiguredFile(path.clone())
            .store()
            .save("https://a", "t")
            .unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

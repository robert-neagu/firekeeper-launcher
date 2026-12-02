//! Where the CLI keeps device tokens.
//!
//! Normally the OS keychain ([`KeyringTokenStore`]). Tests (and machines
//! without a keychain, at the user's own risk) can set
//! `FIREKEEPER_TOKEN_FILE` to a JSON file instead, so no test ever touches
//! the real keychain. The file holds the token in plain text; it is created
//! readable by its owner only on Unix.

use std::collections::BTreeMap;
use std::path::PathBuf;

use firekeeper_storage_server::{KeyringTokenStore, TokenError, TokenStore};

/// The environment variable that switches to a token file.
pub const TOKEN_FILE_ENV: &str = "FIREKEEPER_TOKEN_FILE";

/// The token store to use: the file from [`TOKEN_FILE_ENV`], else the OS
/// keychain.
pub fn token_store() -> Box<dyn TokenStore> {
    match std::env::var_os(TOKEN_FILE_ENV) {
        Some(path) if !path.is_empty() => Box::new(FileTokenStore {
            path: PathBuf::from(path),
        }),
        _ => Box::new(KeyringTokenStore::new()),
    }
}

/// Tokens in a JSON file: server URL → token.
struct FileTokenStore {
    path: PathBuf,
}

impl FileTokenStore {
    fn read(&self) -> Result<BTreeMap<String, String>, TokenError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| self.error(e)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(self.error(err)),
        }
    }

    fn write(&self, tokens: &BTreeMap<String, String>) -> Result<(), TokenError> {
        use std::io::Write;
        let json = serde_json::to_vec_pretty(tokens).map_err(|e| self.error(e))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| self.error(e))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&self.path).map_err(|e| self.error(e))?;
        file.write_all(&json).map_err(|e| self.error(e))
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

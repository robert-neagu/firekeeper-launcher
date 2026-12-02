//! Where a device keeps its server token.
//!
//! The token is a password for the device: it never goes into config files.
//! [`KeyringTokenStore`] keeps it in the OS keychain (Secret Service on
//! Linux, Credential Manager on Windows), one entry per server URL.

use std::collections::HashMap;
use std::sync::Mutex;

/// Errors from a token store.
#[derive(Debug, thiserror::Error)]
#[error("cannot use the token store: {0}")]
pub struct TokenError(String);

impl TokenError {
    /// An error with this message, for other [`TokenStore`]s.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

fn keychain(err: impl std::fmt::Display) -> TokenError {
    TokenError(format!("keychain: {err}"))
}

/// Stores one device token per server.
pub trait TokenStore: Send + Sync {
    /// The token for `server`, if one is stored.
    fn load(&self, server: &str) -> Result<Option<String>, TokenError>;
    /// Stores (or replaces) the token for `server`.
    fn save(&self, server: &str, token: &str) -> Result<(), TokenError>;
    /// Forgets the token for `server`. Forgetting a missing token is fine.
    fn delete(&self, server: &str) -> Result<(), TokenError>;
}

/// The OS keychain. The keychain calls can block briefly; call them off the
/// async runtime (for example in `spawn_blocking`).
#[derive(Debug, Clone)]
pub struct KeyringTokenStore {
    service: String,
}

impl KeyringTokenStore {
    /// Entries are stored under the service name `firekeeper`.
    pub fn new() -> Self {
        Self::with_service("firekeeper")
    }

    /// Entries are stored under `service` (useful to keep test entries
    /// apart).
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, server: &str) -> Result<keyring::Entry, TokenError> {
        keyring::Entry::new(&self.service, server).map_err(keychain)
    }
}

impl Default for KeyringTokenStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenStore for KeyringTokenStore {
    fn load(&self, server: &str) -> Result<Option<String>, TokenError> {
        match self.entry(server)?.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keychain(e)),
        }
    }

    fn save(&self, server: &str, token: &str) -> Result<(), TokenError> {
        self.entry(server)?.set_password(token).map_err(keychain)
    }

    fn delete(&self, server: &str) -> Result<(), TokenError> {
        match self.entry(server)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keychain(e)),
        }
    }
}

/// Tokens in memory, for tests.
#[derive(Debug, Default)]
pub struct MemoryTokenStore {
    tokens: Mutex<HashMap<String, String>>,
}

impl MemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    fn tokens(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.tokens.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl TokenStore for MemoryTokenStore {
    fn load(&self, server: &str) -> Result<Option<String>, TokenError> {
        Ok(self.tokens().get(server).cloned())
    }

    fn save(&self, server: &str, token: &str) -> Result<(), TokenError> {
        self.tokens().insert(server.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, server: &str) -> Result<(), TokenError> {
        self.tokens().remove(server);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip() {
        let store = MemoryTokenStore::new();
        assert_eq!(store.load("https://a").unwrap(), None);
        store.save("https://a", "t1").unwrap();
        store.save("https://b", "t2").unwrap();
        assert_eq!(store.load("https://a").unwrap().as_deref(), Some("t1"));
        store.delete("https://a").unwrap();
        store.delete("https://a").unwrap();
        assert_eq!(store.load("https://a").unwrap(), None);
        assert_eq!(store.load("https://b").unwrap().as_deref(), Some("t2"));
    }

    /// Uses the real OS keychain, so it only runs when asked:
    /// `cargo test -p firekeeper-storage-server -- --ignored`.
    #[test]
    #[ignore = "needs a desktop keychain (Secret Service or Credential Manager)"]
    fn keyring_store_round_trip() {
        let store = KeyringTokenStore::with_service("firekeeper-test");
        let server = "https://firekeeper-test.invalid";
        store.save(server, "secret-token").unwrap();
        assert_eq!(store.load(server).unwrap().as_deref(), Some("secret-token"));
        store.delete(server).unwrap();
        assert_eq!(store.load(server).unwrap(), None);
    }
}

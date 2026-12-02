//! Owner setup, owner sessions, device pairing and device tokens.
//!
//! - **Setup**: on first start there is no owner. A one-time setup token is
//!   generated and printed to the log; it sets the owner password once.
//! - **Owner sessions**: the owner logs in with the password and gets a
//!   session token valid for one hour (kept in memory only).
//! - **Pairing**: the owner starts pairing and gets a 6-digit code valid for
//!   10 minutes. Only one code is active at a time; five wrong attempts
//!   cancel it. A device sends the code and its name and receives a device
//!   token `<device-id>.<secret>`.
//! - **Device tokens**: only an Argon2id hash of the secret is stored.
//!   Verified tokens are cached (by BLAKE3 of the token) so each request does
//!   not pay for Argon2id; revoking a device clears its cache entries.
//!
//! Every hash is Argon2id with the crate's default parameters.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use firekeeper_core::{Device, DeviceId, Os, Timestamp};
use rand_core::{OsRng, RngCore};
use sqlx::{Row, SqlitePool};

/// The user ID of the single owner in v1.
pub const OWNER: &str = "owner";

/// Minimum length of the owner password.
pub const MIN_PASSWORD_LEN: usize = 12;

const SESSION_TTL: Duration = Duration::from_secs(60 * 60);
const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_PAIRING_FAILURES: u32 = 5;
const MAX_LOGIN_FAILURES: u32 = 10;
const LOGIN_LOCKOUT: Duration = Duration::from_secs(5 * 60);

/// Why an auth operation failed.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// Missing, wrong or expired credentials.
    #[error("not authorised")]
    Unauthorized,
    /// The request is not allowed in the current state.
    #[error("{0}")]
    Forbidden(&'static str),
    /// Too many failed attempts.
    #[error("too many failed attempts; try again later")]
    Locked,
    /// The input is unusable.
    #[error("{0}")]
    Invalid(String),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// Hashing failed.
    #[error("hashing failed: {0}")]
    Hash(String),
}

struct Pairing {
    code: String,
    expires: Instant,
    failures: u32,
}

#[derive(Default)]
struct LoginFailures {
    count: u32,
    locked_until: Option<Instant>,
}

/// Auth state shared by all requests.
pub struct Auth {
    pool: SqlitePool,
    setup_token: Mutex<Option<String>>,
    sessions: Mutex<HashMap<String, Instant>>,
    pairing: Mutex<Option<Pairing>>,
    device_cache: Mutex<HashMap<String, DeviceId>>,
    login_failures: Mutex<LoginFailures>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 32 random bytes as hex.
fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Compares two strings without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn cache_key(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

async fn hash_secret(secret: String) -> Result<String, AuthError> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(secret.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| AuthError::Hash(e.to_string()))
    })
    .await
    .map_err(|e| AuthError::Hash(e.to_string()))?
}

async fn verify_secret(secret: String, hash: String) -> Result<bool, AuthError> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hash).map_err(|e| AuthError::Hash(e.to_string()))?;
        Ok(Argon2::default()
            .verify_password(secret.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|e| AuthError::Hash(e.to_string()))?
}

fn timestamp_text(t: Timestamp) -> String {
    t.to_string()
}

fn parse_timestamp(text: &str) -> Option<Timestamp> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).ok()
}

/// A device as the owner sees it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeviceInfo {
    /// The device.
    #[serde(flatten)]
    pub device: Device,
    /// Whether its token was revoked.
    pub revoked: bool,
}

impl Auth {
    /// Loads auth state. Returns the setup token if the server has no owner
    /// yet.
    pub async fn init(pool: SqlitePool) -> Result<(Self, Option<String>), AuthError> {
        let has_owner = sqlx::query("SELECT 1 FROM owner WHERE user_id = ?")
            .bind(OWNER)
            .fetch_optional(&pool)
            .await?
            .is_some();
        let setup_token = (!has_owner).then(random_secret);
        let auth = Self {
            pool,
            setup_token: Mutex::new(setup_token.clone()),
            sessions: Mutex::new(HashMap::new()),
            pairing: Mutex::new(None),
            device_cache: Mutex::new(HashMap::new()),
            login_failures: Mutex::new(LoginFailures::default()),
        };
        Ok((auth, setup_token))
    }

    /// Sets the owner password with the one-time setup token.
    pub async fn setup(&self, token: &str, password: &str) -> Result<(), AuthError> {
        {
            let current = lock(&self.setup_token);
            match current.as_deref() {
                Some(expected) if same(expected, token) => {}
                Some(_) => return Err(AuthError::Unauthorized),
                None => return Err(AuthError::Forbidden("the server is already set up")),
            }
        }
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(AuthError::Invalid(format!(
                "the password must have at least {MIN_PASSWORD_LEN} characters"
            )));
        }
        let hash = hash_secret(password.to_owned()).await?;
        // Take the token now, so two racing setups cannot both succeed.
        if lock(&self.setup_token).take().is_none() {
            return Err(AuthError::Forbidden("the server is already set up"));
        }
        sqlx::query("INSERT INTO owner (user_id, password_hash, created_at) VALUES (?, ?, ?)")
            .bind(OWNER)
            .bind(hash)
            .bind(timestamp_text(Timestamp::now()))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Checks the owner password and starts a session.
    pub async fn login(&self, password: &str) -> Result<String, AuthError> {
        {
            let failures = lock(&self.login_failures);
            if failures.locked_until.is_some_and(|t| Instant::now() < t) {
                return Err(AuthError::Locked);
            }
        }
        let row = sqlx::query("SELECT password_hash FROM owner WHERE user_id = ?")
            .bind(OWNER)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(AuthError::Forbidden("the server is not set up yet"))?;
        let ok = verify_secret(password.to_owned(), row.get(0)).await?;
        if !ok {
            let mut failures = lock(&self.login_failures);
            failures.count += 1;
            if failures.count >= MAX_LOGIN_FAILURES {
                failures.count = 0;
                failures.locked_until = Some(Instant::now() + LOGIN_LOCKOUT);
            }
            return Err(AuthError::Unauthorized);
        }
        *lock(&self.login_failures) = LoginFailures::default();
        let session = random_secret();
        let mut sessions = lock(&self.sessions);
        let now = Instant::now();
        sessions.retain(|_, expires| *expires > now);
        sessions.insert(cache_key(&session), now + SESSION_TTL);
        Ok(session)
    }

    /// Whether `token` is a live owner session.
    pub fn is_owner(&self, token: &str) -> bool {
        lock(&self.sessions)
            .get(&cache_key(token))
            .is_some_and(|expires| *expires > Instant::now())
    }

    /// Starts pairing; replaces any active code.
    pub fn start_pairing(&self) -> (String, Duration) {
        let code = format!("{:06}", OsRng.next_u32() % 1_000_000);
        *lock(&self.pairing) = Some(Pairing {
            code: code.clone(),
            expires: Instant::now() + PAIRING_TTL,
            failures: 0,
        });
        (code, PAIRING_TTL)
    }

    /// Pairs a device with a code. Returns its ID and token.
    pub async fn complete_pairing(
        &self,
        code: &str,
        name: &str,
        os: Os,
    ) -> Result<(DeviceId, String), AuthError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err(AuthError::Invalid(
                "the device name must have 1 to 100 characters".into(),
            ));
        }
        {
            let mut pairing = lock(&self.pairing);
            let Some(active) = pairing.as_mut() else {
                return Err(AuthError::Unauthorized);
            };
            if Instant::now() > active.expires {
                *pairing = None;
                return Err(AuthError::Unauthorized);
            }
            if !same(&active.code, code) {
                active.failures += 1;
                if active.failures >= MAX_PAIRING_FAILURES {
                    *pairing = None;
                }
                return Err(AuthError::Unauthorized);
            }
            *pairing = None;
        }
        let id = DeviceId::generate();
        let secret = random_secret();
        let hash = hash_secret(secret.clone()).await?;
        let os_text = match os {
            Os::Linux => "linux",
            Os::Windows => "windows",
            _ => "other",
        };
        sqlx::query(
            "INSERT INTO devices (id, user_id, name, os, token_hash, paired_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(OWNER)
        .bind(name)
        .bind(os_text)
        .bind(hash)
        .bind(timestamp_text(Timestamp::now()))
        .execute(&self.pool)
        .await?;
        Ok((id, format!("{id}.{secret}")))
    }

    /// The device a token belongs to, if it is valid and not revoked.
    pub async fn authenticate_device(&self, token: &str) -> Result<DeviceId, AuthError> {
        let key = cache_key(token);
        if let Some(id) = lock(&self.device_cache).get(&key) {
            return Ok(*id);
        }
        let (id_text, secret) = token.split_once('.').ok_or(AuthError::Unauthorized)?;
        let id: DeviceId = id_text.parse().map_err(|_| AuthError::Unauthorized)?;
        let row = sqlx::query(
            "SELECT token_hash FROM devices WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
        )
        .bind(id.to_string())
        .bind(OWNER)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AuthError::Unauthorized)?;
        if !verify_secret(secret.to_owned(), row.get(0)).await? {
            return Err(AuthError::Unauthorized);
        }
        lock(&self.device_cache).insert(key, id);
        Ok(id)
    }

    /// Every paired device, oldest first.
    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, AuthError> {
        let rows = sqlx::query(
            "SELECT id, name, os, paired_at, revoked_at FROM devices WHERE user_id = ? \
             ORDER BY paired_at",
        )
        .bind(OWNER)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::new();
        for row in rows {
            let id: String = row.get(0);
            let os: String = row.get(2);
            let paired: String = row.get(3);
            let revoked: Option<String> = row.get(4);
            out.push(DeviceInfo {
                device: Device {
                    id: id
                        .parse()
                        .map_err(|_| AuthError::Invalid(format!("bad device id {id}")))?,
                    name: row.get(1),
                    os: serde_json::from_value(serde_json::Value::String(os)).unwrap_or(Os::Other),
                    paired_at: parse_timestamp(&paired)
                        .ok_or_else(|| AuthError::Invalid(format!("bad time {paired}")))?,
                },
                revoked: revoked.is_some(),
            });
        }
        Ok(out)
    }

    /// Revokes a device's token. Returns false if there is no such device.
    pub async fn revoke(&self, id: DeviceId) -> Result<bool, AuthError> {
        let result = sqlx::query(
            "UPDATE devices SET revoked_at = COALESCE(revoked_at, ?) WHERE id = ? AND user_id = ?",
        )
        .bind(timestamp_text(Timestamp::now()))
        .bind(id.to_string())
        .bind(OWNER)
        .execute(&self.pool)
        .await?;
        lock(&self.device_cache).retain(|_, cached| *cached != id);
        Ok(result.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare() {
        assert!(same("123456", "123456"));
        assert!(!same("123456", "123457"));
        assert!(!same("123", "1234"));
    }

    #[test]
    fn secrets_are_long_and_different() {
        let (a, b) = (random_secret(), random_secret());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}

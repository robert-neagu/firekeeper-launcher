//! A [`StorageBackend`] that stores saves on a Firekeeper server, device
//! pairing, and where the device token is kept.
//!
//! - [`ServerStorage`] implements the trait over the server's `/api/v1`
//!   endpoints, streaming blobs in both directions.
//! - [`pair`] exchanges a pairing code for a device token.
//! - [`ServerStorage::take_lock`] and [`ServerStorage::release_lock`] mark a
//!   game as being played on this device (soft locks: never blocking).
//! - [`TokenStore`] keeps that token: [`KeyringTokenStore`] in the OS
//!   keychain (Secret Service on Linux, Credential Manager on Windows),
//!   [`MemoryTokenStore`] for tests.

mod token;

use async_trait::async_trait;
use firekeeper_core::{
    BlobStream, CommitOutcome, DeviceId, Error, GameId, Hash, Os, Result, SaveVersion,
    StorageBackend, Timestamp, VersionId,
};
use futures_util::TryStreamExt;
use reqwest::{Response, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio_util::io::{ReaderStream, StreamReader};

pub use token::{KeyringTokenStore, MemoryTokenStore, TokenError, TokenStore};

/// Errors specific to talking to a server, wrapped in
/// [`firekeeper_core::Error::Other`] so callers can tell them apart.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    /// The server rejected the device token (wrong, or the device was
    /// revoked). The device must be paired again.
    #[error("the server rejected this device's token; pair the device again")]
    Unauthorized,
    /// The server answered with an unexpected error.
    #[error("the server answered {status}: {message}")]
    Http {
        /// HTTP status.
        status: u16,
        /// The server's message.
        message: String,
    },
}

/// The body of an error response.
#[derive(Debug, Default, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    missing: Vec<Hash>,
}

fn transport(err: reqwest::Error) -> Error {
    Error::Unavailable(format!("cannot reach the server: {err}"))
}

/// Turns a non-success response into the matching [`Error`].
async fn error_from(response: Response) -> Error {
    let status = response.status();
    let body: ErrorBody = response.json().await.unwrap_or_default();
    let message = if body.message.is_empty() {
        status.to_string()
    } else {
        body.message
    };
    match status {
        StatusCode::UNAUTHORIZED => Error::Other(Box::new(ClientError::Unauthorized)),
        StatusCode::NOT_FOUND => Error::NotFound(message),
        StatusCode::FORBIDDEN if body.error == "not_allowed" => Error::NotAllowed(message),
        StatusCode::BAD_REQUEST => Error::InvalidData(message),
        StatusCode::UNPROCESSABLE_ENTITY if body.error == "missing_blobs" => {
            Error::MissingBlobs(body.missing)
        }
        s if s.is_server_error() => Error::Unavailable(message),
        s => Error::Other(Box::new(ClientError::Http {
            status: s.as_u16(),
            message,
        })),
    }
}

/// Returns the response if it succeeded, the matching error otherwise.
async fn ok(response: Response) -> Result<Response> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(error_from(response).await)
    }
}

/// Saves stored on a Firekeeper server, as one paired device.
pub struct ServerStorage {
    base: String,
    token: String,
    client: reqwest::Client,
}

impl ServerStorage {
    /// A backend for the server at `base_url` (such as
    /// `https://saves.example.com`), using this device's token.
    pub fn new(base_url: &str, token: impl Into<String>) -> Result<Self> {
        Ok(Self {
            base: base_url.trim_end_matches('/').to_owned(),
            token: token.into(),
            client: client()?,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v1/{path}", self.base)
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(self.url(path)).bearer_auth(&self.token)
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.post(self.url(path)).bearer_auth(&self.token)
    }

    /// Marks `game` as being played on this device. Returns the other
    /// device that was playing it, if any, so the user can be warned; the
    /// lock is taken either way.
    pub async fn take_lock(&self, game: GameId) -> Result<Option<LockHolder>> {
        #[derive(Deserialize)]
        struct Answer {
            other: Option<LockHolder>,
        }
        let response = self
            .post(&format!("games/{game}/lock"))
            .send()
            .await
            .map_err(transport)?;
        let answer: Answer = ok(response).await?.json().await.map_err(transport)?;
        Ok(answer.other)
    }

    /// Releases `game`'s lock if this device holds it.
    pub async fn release_lock(&self, game: GameId) -> Result<()> {
        let response = self
            .client
            .delete(self.url(&format!("games/{game}/lock")))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(transport)?;
        ok(response).await?;
        Ok(())
    }
}

/// The device that held a game's soft lock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LockHolder {
    /// Its ID.
    pub device: DeviceId,
    /// Its name on the server, if it is still paired.
    #[serde(default)]
    pub name: Option<String>,
    /// When it started playing.
    pub since: Timestamp,
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("firekeeper/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(transport)
}

/// The result of [`pair`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pairing {
    /// The ID the server gave this device.
    pub device_id: DeviceId,
    /// The device token. Store it with a [`TokenStore`]; it is shown once.
    pub token: String,
}

/// Pairs this device with the server at `base_url` using a code the owner
/// started.
pub async fn pair(base_url: &str, code: &str, name: &str, os: Os) -> Result<Pairing> {
    let url = format!("{}/api/v1/pair/complete", base_url.trim_end_matches('/'));
    let response = client()?
        .post(url)
        .json(&json!({ "code": code, "name": name, "os": os }))
        .send()
        .await
        .map_err(transport)?;
    ok(response)
        .await?
        .json()
        .await
        .map_err(|e| Error::InvalidData(e.to_string()))
}

#[async_trait]
impl StorageBackend for ServerStorage {
    fn id(&self) -> &'static str {
        "firekeeper-server"
    }

    async fn head(&self, game: GameId) -> Result<Option<SaveVersion>> {
        let response = self
            .get(&format!("games/{game}/head"))
            .send()
            .await
            .map_err(transport)?;
        ok(response)
            .await?
            .json()
            .await
            .map_err(|e| Error::InvalidData(e.to_string()))
    }

    async fn list_versions(&self, game: GameId) -> Result<Vec<SaveVersion>> {
        let response = self
            .get(&format!("games/{game}/versions"))
            .send()
            .await
            .map_err(transport)?;
        ok(response)
            .await?
            .json()
            .await
            .map_err(|e| Error::InvalidData(e.to_string()))
    }

    async fn missing_blobs(&self, hashes: &[Hash]) -> Result<Vec<Hash>> {
        #[derive(Deserialize)]
        struct Missing {
            missing: Vec<Hash>,
        }
        let response = self
            .post("blobs/missing")
            .json(&json!({ "hashes": hashes }))
            .send()
            .await
            .map_err(transport)?;
        let body: Missing = ok(response)
            .await?
            .json()
            .await
            .map_err(|e| Error::InvalidData(e.to_string()))?;
        Ok(body.missing)
    }

    async fn put_blob(&self, hash: Hash, data: BlobStream) -> Result<()> {
        let body = reqwest::Body::wrap_stream(ReaderStream::new(data));
        let response = self
            .client
            .put(self.url(&format!("blobs/{hash}")))
            .bearer_auth(&self.token)
            .body(body)
            .send()
            .await
            .map_err(transport)?;
        ok(response).await.map(drop)
    }

    async fn get_blob(&self, hash: Hash) -> Result<BlobStream> {
        let response = self
            .get(&format!("blobs/{hash}"))
            .send()
            .await
            .map_err(transport)?;
        let stream = ok(response)
            .await?
            .bytes_stream()
            .map_err(std::io::Error::other);
        Ok(Box::pin(StreamReader::new(stream)))
    }

    async fn commit(&self, version: SaveVersion) -> Result<CommitOutcome> {
        #[derive(Deserialize)]
        struct ConflictBody {
            head: SaveVersion,
        }
        let response = self
            .post(&format!("games/{}/commit", version.game))
            .json(&version)
            .send()
            .await
            .map_err(transport)?;
        if response.status() == StatusCode::CONFLICT {
            let body: ConflictBody = response
                .json()
                .await
                .map_err(|e| Error::InvalidData(e.to_string()))?;
            return Ok(CommitOutcome::Conflict { head: body.head });
        }
        ok(response).await?;
        Ok(CommitOutcome::Committed)
    }

    async fn set_pinned(&self, game: GameId, version: VersionId, pinned: bool) -> Result<()> {
        let response = self
            .post(&format!("games/{game}/versions/{version}/pin"))
            .json(&json!({ "pinned": pinned }))
            .send()
            .await
            .map_err(transport)?;
        ok(response).await.map(drop)
    }

    async fn delete_version(&self, game: GameId, version: VersionId) -> Result<()> {
        let response = self
            .client
            .delete(self.url(&format!("games/{game}/versions/{version}")))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(transport)?;
        ok(response).await.map(drop)
    }

    async fn remove_unreferenced_blobs(&self) -> Result<u64> {
        #[derive(Deserialize)]
        struct Removed {
            removed: u64,
        }
        let response = self.post("blobs/cleanup").send().await.map_err(transport)?;
        let body: Removed = ok(response)
            .await?
            .json()
            .await
            .map_err(|e| Error::InvalidData(e.to_string()))?;
        Ok(body.removed)
    }
}

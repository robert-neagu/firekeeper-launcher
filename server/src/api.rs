//! HTTP routes under `/api/v1`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use firekeeper_core::{
    CommitOutcome, DeviceId, GameId, Hash, Os, SaveVersion, StorageBackend, VersionId,
};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio_util::io::{ReaderStream, StreamReader};

use crate::auth::{Auth, AuthError};
use crate::locks::Locks;

/// Largest JSON body accepted (a commit with a very large file list).
const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;

/// State shared by every request.
#[derive(Clone)]
pub struct AppState {
    /// Versions and blobs.
    pub storage: Arc<dyn StorageBackend>,
    /// Owner and devices.
    pub auth: Arc<Auth>,
    /// Allow setup, login and pairing over plain HTTP (LAN testing only).
    pub insecure_local: bool,
    /// Which device is playing which game.
    pub locks: Arc<Locks>,
}

/// An error response: `{"error": code, "message": text}` plus extra fields.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    extra: Option<serde_json::Value>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            extra: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.code, "message": self.message });
        if let (Some(extra), Some(map)) = (self.extra, body.as_object_mut()) {
            if let Some(extra) = extra.as_object() {
                map.extend(extra.clone());
            }
        }
        (self.status, Json(body)).into_response()
    }
}

impl From<firekeeper_core::Error> for ApiError {
    fn from(err: firekeeper_core::Error) -> Self {
        use firekeeper_core::Error as E;
        let message = err.to_string();
        match err {
            E::NotFound(_) => Self::new(StatusCode::NOT_FOUND, "not_found", message),
            E::NotAllowed(_) => Self::new(StatusCode::FORBIDDEN, "not_allowed", message),
            E::InvalidData(_) | E::Template(_) => {
                Self::new(StatusCode::BAD_REQUEST, "invalid_data", message)
            }
            E::MissingBlobs(missing) => Self {
                extra: Some(json!({ "missing": missing })),
                ..Self::new(StatusCode::UNPROCESSABLE_ENTITY, "missing_blobs", message)
            },
            other => {
                tracing::error!(error = %other, "storage error");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error",
                )
            }
        }
    }
}

impl From<AuthError> for ApiError {
    fn from(err: AuthError) -> Self {
        let message = err.to_string();
        match err {
            AuthError::Unauthorized => Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message),
            AuthError::Forbidden(_) => Self::new(StatusCode::FORBIDDEN, "forbidden", message),
            AuthError::Locked => Self::new(StatusCode::TOO_MANY_REQUESTS, "locked", message),
            AuthError::Invalid(_) => Self::new(StatusCode::BAD_REQUEST, "invalid", message),
            AuthError::Db(_) | AuthError::Hash(_) => {
                tracing::error!(error = %err, "auth error");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error",
                )
            }
        }
    }
}

type ApiResult<T> = Result<T, ApiError>;

/// All routes.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/setup", get(setup_page))
        .route("/api/v1/health", get(health))
        .route("/api/v1/setup", post(setup))
        .route("/api/v1/owner/login", post(login))
        .route("/api/v1/pair/start", post(pair_start))
        .route("/api/v1/pair/complete", post(pair_complete))
        .route("/api/v1/devices", get(list_devices))
        .route("/api/v1/devices/{id}", delete(revoke_device))
        .route("/api/v1/games/{game}/head", get(head))
        .route("/api/v1/games/{game}/versions", get(versions))
        .route("/api/v1/games/{game}/commit", post(commit))
        .route(
            "/api/v1/games/{game}/lock",
            post(take_lock).delete(release_lock),
        )
        .route(
            "/api/v1/games/{game}/versions/{version}",
            delete(delete_version),
        )
        .route("/api/v1/games/{game}/versions/{version}/pin", post(pin))
        .route("/api/v1/blobs/missing", post(missing_blobs))
        .route("/api/v1/blobs/cleanup", post(cleanup_blobs))
        .route("/api/v1/blobs/{hash}", put(put_blob).get(get_blob))
        .layer(DefaultBodyLimit::max(MAX_JSON_BYTES))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(state)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// Setup, login and pairing send secrets, so they need HTTPS (as reported by
/// the reverse proxy) unless the server runs with `--insecure-local`.
fn require_secure(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    let https = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"));
    if https || state.insecure_local {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "https_required",
            "this needs HTTPS through a reverse proxy; for LAN testing start the server \
             with --insecure-local",
        ))
    }
}

fn require_owner(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    match bearer(headers) {
        Some(token) if state.auth.is_owner(token) => Ok(()),
        _ => Err(AuthError::Unauthorized.into()),
    }
}

async fn require_device(state: &AppState, headers: &HeaderMap) -> ApiResult<DeviceId> {
    let token = bearer(headers).ok_or(AuthError::Unauthorized)?;
    Ok(state.auth.authenticate_device(token).await?)
}

fn parse<T: std::str::FromStr>(text: &str, what: &'static str) -> ApiResult<T> {
    text.parse().map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid",
            format!("invalid {what}"),
        )
    })
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") }))
}

async fn setup_page() -> Html<&'static str> {
    Html(include_str!("setup.html"))
}

#[derive(Deserialize)]
struct SetupBody {
    token: String,
    password: String,
}

async fn setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SetupBody>,
) -> ApiResult<StatusCode> {
    require_secure(&state, &headers)?;
    state.auth.setup(&body.token, &body.password).await?;
    tracing::info!("owner password set");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> ApiResult<Json<serde_json::Value>> {
    require_secure(&state, &headers)?;
    let session = state.auth.login(&body.password).await?;
    Ok(Json(json!({ "session": session })))
}

async fn pair_start(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    require_secure(&state, &headers)?;
    require_owner(&state, &headers)?;
    let (code, ttl) = state.auth.start_pairing();
    Ok(Json(
        json!({ "code": code, "expires_in_secs": ttl.as_secs() }),
    ))
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
    name: String,
    os: Os,
}

async fn pair_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PairBody>,
) -> ApiResult<Json<serde_json::Value>> {
    require_secure(&state, &headers)?;
    let (device, token) = state
        .auth
        .complete_pairing(&body.code, &body.name, body.os)
        .await?;
    tracing::info!(%device, name = %body.name, "device paired");
    Ok(Json(json!({ "device_id": device, "token": token })))
}

async fn list_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    require_owner(&state, &headers)?;
    Ok(Json(json!({ "devices": state.auth.devices().await? })))
}

async fn revoke_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    require_owner(&state, &headers)?;
    let id: DeviceId = parse(&id, "device id")?;
    if state.auth.revoke(id).await? {
        tracing::info!(device = %id, "device revoked");
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such device",
        ))
    }
}

async fn head(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(game): Path<String>,
) -> ApiResult<Json<Option<SaveVersion>>> {
    require_device(&state, &headers).await?;
    let game: GameId = parse(&game, "game id")?;
    Ok(Json(state.storage.head(game).await?))
}

/// Takes the game's soft lock for this device; names the device that held
/// it, if any, so the client can warn. Never refuses.
async fn take_lock(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(game): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let device = require_device(&state, &headers).await?;
    let game: GameId = parse(&game, "game id")?;
    let other = match state.locks.take(game, device) {
        None => serde_json::Value::Null,
        Some(holder) => {
            let name = state
                .auth
                .devices()
                .await?
                .into_iter()
                .find(|d| d.device.id == holder.device)
                .map(|d| d.device.name);
            json!({ "device": holder.device, "name": name, "since": holder.since })
        }
    };
    Ok(Json(json!({ "other": other })))
}

/// Releases the game's soft lock if this device holds it.
async fn release_lock(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(game): Path<String>,
) -> ApiResult<StatusCode> {
    let device = require_device(&state, &headers).await?;
    let game: GameId = parse(&game, "game id")?;
    state.locks.release(game, device);
    Ok(StatusCode::NO_CONTENT)
}

async fn versions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(game): Path<String>,
) -> ApiResult<Json<Vec<SaveVersion>>> {
    require_device(&state, &headers).await?;
    let game: GameId = parse(&game, "game id")?;
    Ok(Json(state.storage.list_versions(game).await?))
}

async fn commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(game): Path<String>,
    Json(mut version): Json<SaveVersion>,
) -> ApiResult<Response> {
    let device = require_device(&state, &headers).await?;
    // Record who really uploaded it; never trust the client's claim.
    version.device = device;
    let game: GameId = parse(&game, "game id")?;
    if version.game != game {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid",
            "the version belongs to another game",
        ));
    }
    let id = version.id;
    match state.storage.commit(version).await? {
        CommitOutcome::Committed => {
            tracing::info!(%game, version = %id, %device, "committed");
            Ok((StatusCode::OK, Json(json!({ "result": "committed" }))).into_response())
        }
        CommitOutcome::Conflict { head } => Ok((
            StatusCode::CONFLICT,
            Json(json!({ "error": "conflict", "message": "the head has moved", "head": head })),
        )
            .into_response()),
    }
}

#[derive(Deserialize)]
struct PinBody {
    pinned: bool,
}

async fn pin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((game, version)): Path<(String, String)>,
    Json(body): Json<PinBody>,
) -> ApiResult<StatusCode> {
    require_device(&state, &headers).await?;
    let game: GameId = parse(&game, "game id")?;
    let version: VersionId = parse(&version, "version id")?;
    state.storage.set_pinned(game, version, body.pinned).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_version(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((game, version)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    require_device(&state, &headers).await?;
    let game: GameId = parse(&game, "game id")?;
    let version: VersionId = parse(&version, "version id")?;
    state.storage.delete_version(game, version).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes blobs no version uses (older than the server's grace period).
async fn cleanup_blobs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    require_device(&state, &headers).await?;
    let removed = state.storage.remove_unreferenced_blobs().await?;
    Ok(Json(json!({ "removed": removed })))
}

#[derive(Deserialize)]
struct MissingBody {
    hashes: Vec<Hash>,
}

async fn missing_blobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<MissingBody>,
) -> ApiResult<Json<serde_json::Value>> {
    require_device(&state, &headers).await?;
    let missing = state.storage.missing_blobs(&body.hashes).await?;
    Ok(Json(json!({ "missing": missing })))
}

async fn put_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(hash): Path<String>,
    body: Body,
) -> ApiResult<StatusCode> {
    require_device(&state, &headers).await?;
    let hash: Hash = parse(&hash, "hash")?;
    let stream = body.into_data_stream().map_err(std::io::Error::other);
    state
        .storage
        .put_blob(hash, Box::pin(StreamReader::new(stream)))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> ApiResult<Response> {
    require_device(&state, &headers).await?;
    let hash: Hash = parse(&hash, "hash")?;
    let blob = state.storage.get_blob(hash).await?;
    Ok((
        [(header::CONTENT_TYPE, "application/octet-stream")],
        Body::from_stream(ReaderStream::new(blob)),
    )
        .into_response())
}

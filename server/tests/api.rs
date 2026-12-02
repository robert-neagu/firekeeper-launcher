//! The HTTP API, driven in memory through the router (no network).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use firekeeper_core::testing::hash_of;
use firekeeper_core::{
    DeviceId, FileEntry, GameId, Hash, PathTemplate, RelPath, SaveVersion, Timestamp, VersionId,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";

struct Server {
    router: Router,
    setup_token: Option<String>,
    _dir: tempfile::TempDir,
}

async fn server(insecure_local: bool) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let s = firekeeper_server::open(dir.path(), insecure_local)
        .await
        .unwrap();
    Server {
        router: s.router,
        setup_token: s.setup_token,
        _dir: dir,
    }
}

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

async fn call(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    https: bool,
    body: Body,
    json_body: bool,
) -> Reply {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    if https {
        req = req.header("x-forwarded-proto", "https");
    }
    if json_body {
        req = req.header("content-type", "application/json");
    }
    let response = router
        .clone()
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Reply { status, body }
}

async fn get(router: &Router, uri: &str, token: Option<&str>) -> Reply {
    call(router, "GET", uri, token, true, Body::empty(), false).await
}

async fn post(router: &Router, uri: &str, token: Option<&str>, body: Value) -> Reply {
    call(
        router,
        "POST",
        uri,
        token,
        true,
        Body::from(body.to_string()),
        true,
    )
    .await
}

/// Sets up the owner, logs in, pairs one device. Returns (owner session,
/// device id, device token).
async fn ready(s: &Server) -> (String, String, String) {
    let token = s.setup_token.clone().unwrap();
    let r = post(
        &s.router,
        "/api/v1/setup",
        None,
        json!({"token": token, "password": PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let session = post(
        &s.router,
        "/api/v1/owner/login",
        None,
        json!({"password": PASSWORD}),
    )
    .await
    .json()["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let (id, device) = pair(s, &session, "Deck").await;
    (session, id, device)
}

async fn pair(s: &Server, session: &str, name: &str) -> (String, String) {
    let code = post(&s.router, "/api/v1/pair/start", Some(session), json!({}))
        .await
        .json()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = post(
        &s.router,
        "/api/v1/pair/complete",
        None,
        json!({"code": code, "name": name, "os": "linux"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    let body = r.json();
    (
        body["device_id"].as_str().unwrap().to_owned(),
        body["token"].as_str().unwrap().to_owned(),
    )
}

#[tokio::test]
async fn health_needs_no_auth() {
    let s = server(false).await;
    let r = call(
        &s.router,
        "GET",
        "/api/v1/health",
        None,
        false,
        Body::empty(),
        false,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["status"], "ok");
    let page = call(
        &s.router,
        "GET",
        "/setup",
        None,
        false,
        Body::empty(),
        false,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
}

#[tokio::test]
async fn setup_works_once_and_needs_https() {
    let s = server(false).await;
    let token = s.setup_token.clone().unwrap();
    let body = json!({"token": token, "password": PASSWORD});

    // Plain HTTP is refused without --insecure-local.
    let plain = call(
        &s.router,
        "POST",
        "/api/v1/setup",
        None,
        false,
        Body::from(body.to_string()),
        true,
    )
    .await;
    assert_eq!(plain.status, StatusCode::FORBIDDEN);
    assert_eq!(plain.json()["error"], "https_required");

    let wrong = post(
        &s.router,
        "/api/v1/setup",
        None,
        json!({"token": "nope", "password": PASSWORD}),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let short = post(
        &s.router,
        "/api/v1/setup",
        None,
        json!({"token": token, "password": "short"}),
    )
    .await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST);

    assert_eq!(
        post(&s.router, "/api/v1/setup", None, body.clone())
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post(&s.router, "/api/v1/setup", None, body).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn insecure_local_allows_plain_http() {
    let s = server(true).await;
    let token = s.setup_token.clone().unwrap();
    let r = call(
        &s.router,
        "POST",
        "/api/v1/setup",
        None,
        false,
        Body::from(json!({"token": token, "password": PASSWORD}).to_string()),
        true,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn reopening_keeps_the_owner_and_issues_no_new_setup_token() {
    let dir = tempfile::tempdir().unwrap();
    let first = firekeeper_server::open(dir.path(), false).await.unwrap();
    let token = first.setup_token.unwrap();
    let r = post(
        &first.router,
        "/api/v1/setup",
        None,
        json!({"token": token, "password": PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    drop(first.router);
    let second = firekeeper_server::open(dir.path(), false).await.unwrap();
    assert!(second.setup_token.is_none());
}

#[tokio::test]
async fn owner_endpoints_need_a_session() {
    let s = server(false).await;
    let (session, _, device) = ready(&s).await;
    let bad = post(
        &s.router,
        "/api/v1/owner/login",
        None,
        json!({"password": "wrong password!"}),
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        post(&s.router, "/api/v1/pair/start", None, json!({}))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    // A device token is not an owner session.
    assert_eq!(
        get(&s.router, "/api/v1/devices", Some(&device))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&s.router, "/api/v1/devices", Some(&session))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn wrong_pairing_codes_cancel_the_code() {
    let s = server(false).await;
    let (session, _, _) = ready(&s).await;
    let code = post(&s.router, "/api/v1/pair/start", Some(&session), json!({}))
        .await
        .json()["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for _ in 0..5 {
        let r = post(
            &s.router,
            "/api/v1/pair/complete",
            None,
            json!({"code": wrong, "name": "x", "os": "linux"}),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = post(
        &s.router,
        "/api/v1/pair/complete",
        None,
        json!({"code": code, "name": "x", "os": "linux"}),
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "the right code no longer works"
    );
}

#[tokio::test]
async fn revoked_devices_lose_access() {
    let s = server(false).await;
    let (session, id, device) = ready(&s).await;
    let game = GameId::generate();
    let head = format!("/api/v1/games/{game}/head");
    assert_eq!(
        get(&s.router, &head, Some(&device)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        get(&s.router, &head, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&s.router, &head, Some("bogus.token")).await.status,
        StatusCode::UNAUTHORIZED
    );

    let r = call(
        &s.router,
        "DELETE",
        &format!("/api/v1/devices/{id}"),
        Some(&session),
        true,
        Body::empty(),
        false,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        get(&s.router, &head, Some(&device)).await.status,
        StatusCode::UNAUTHORIZED
    );

    let devices = get(&s.router, "/api/v1/devices", Some(&session))
        .await
        .json();
    assert_eq!(devices["devices"][0]["name"], "Deck");
    assert_eq!(devices["devices"][0]["revoked"], true);
}

fn version(game: GameId, parent: Option<VersionId>, hash: Hash, size: u64) -> SaveVersion {
    SaveVersion {
        id: VersionId::generate(),
        game,
        device: DeviceId::generate(),
        parent,
        manifest: vec![FileEntry {
            root: PathTemplate::new("<root>/saves"),
            path: RelPath::new("slot.sav").unwrap(),
            size,
            hash,
            mtime: Timestamp::now(),
        }],
        size,
        created_at: Timestamp::now(),
        pinned: false,
    }
}

async fn put_blob(router: &Router, token: &str, bytes: &'static [u8], claimed: Hash) -> Reply {
    call(
        router,
        "PUT",
        &format!("/api/v1/blobs/{claimed}"),
        Some(token),
        true,
        Body::from(bytes),
        false,
    )
    .await
}

#[tokio::test]
async fn saves_round_trip_through_the_api() {
    let s = server(false).await;
    let (_, device_id, device) = ready(&s).await;
    let device_id: DeviceId = device_id.parse().unwrap();
    let r = &s.router;
    let t = Some(device.as_str());
    let game = GameId::generate();
    let hash = hash_of(b"progress");

    // Blobs.
    let missing = post(r, "/api/v1/blobs/missing", t, json!({"hashes": [hash]})).await;
    assert_eq!(missing.json()["missing"], json!([hash]));
    assert_eq!(
        put_blob(r, &device, b"tampered", hash).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_blob(r, &device, b"progress", hash).await.status,
        StatusCode::NO_CONTENT
    );
    let blob = get(r, &format!("/api/v1/blobs/{hash}"), t).await;
    assert_eq!(blob.body, b"progress");
    let absent = get(r, &format!("/api/v1/blobs/{}", hash_of(b"nothing")), t).await;
    assert_eq!(absent.status, StatusCode::NOT_FOUND);

    // Commits.
    let commit_uri = format!("/api/v1/games/{game}/commit");
    let first = version(game, None, hash, 8);
    let ok = post(r, &commit_uri, t, serde_json::to_value(&first).unwrap()).await;
    assert_eq!(ok.status, StatusCode::OK, "{:?}", ok.json());
    let second = version(game, Some(first.id), hash, 8);
    assert_eq!(
        post(r, &commit_uri, t, serde_json::to_value(&second).unwrap())
            .await
            .status,
        StatusCode::OK
    );

    let stale = version(game, Some(first.id), hash, 8);
    let conflict = post(r, &commit_uri, t, serde_json::to_value(&stale).unwrap()).await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    assert_eq!(conflict.json()["head"]["id"], json!(second.id));

    let absent_hash = hash_of(b"never uploaded");
    let lacking = version(game, Some(second.id), absent_hash, 3);
    let missing = post(r, &commit_uri, t, serde_json::to_value(&lacking).unwrap()).await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(missing.json()["missing"], json!([absent_hash]));

    let other_game = version(GameId::generate(), None, hash, 8);
    assert_eq!(
        post(
            r,
            &commit_uri,
            t,
            serde_json::to_value(&other_game).unwrap()
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );

    // Reading.
    // The server records the authenticated device, not the one the client
    // claimed (the versions above were built with random device IDs).
    let first = SaveVersion {
        device: device_id,
        ..first
    };
    let second = SaveVersion {
        device: device_id,
        ..second
    };
    let head: SaveVersion =
        serde_json::from_slice(&get(r, &format!("/api/v1/games/{game}/head"), t).await.body)
            .unwrap();
    assert_eq!(head, second);
    let list: Vec<SaveVersion> = serde_json::from_slice(
        &get(r, &format!("/api/v1/games/{game}/versions"), t)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(list, [second.clone(), first.clone()]);

    // Pin, and the delete rules.
    let pin = post(
        r,
        &format!("/api/v1/games/{game}/versions/{}/pin", first.id),
        t,
        json!({"pinned": true}),
    )
    .await;
    assert_eq!(pin.status, StatusCode::NO_CONTENT);
    let del = |v: VersionId| format!("/api/v1/games/{game}/versions/{v}");
    let pinned = call(r, "DELETE", &del(first.id), t, true, Body::empty(), false).await;
    assert_eq!(pinned.status, StatusCode::FORBIDDEN);
    let head_del = call(r, "DELETE", &del(second.id), t, true, Body::empty(), false).await;
    assert_eq!(head_del.status, StatusCode::FORBIDDEN);
    post(
        r,
        &format!("/api/v1/games/{game}/versions/{}/pin", first.id),
        t,
        json!({"pinned": false}),
    )
    .await;
    let gone = call(r, "DELETE", &del(first.id), t, true, Body::empty(), false).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    let unknown = call(
        r,
        "DELETE",
        &del(VersionId::generate()),
        t,
        true,
        Body::empty(),
        false,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bad_ids_are_rejected() {
    let s = server(false).await;
    let (_, _, device) = ready(&s).await;
    let r = get(&s.router, "/api/v1/games/not-a-uuid/head", Some(&device)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = get(&s.router, "/api/v1/blobs/xyz", Some(&device)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

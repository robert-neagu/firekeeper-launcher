//! Every endpoint in `schemas/openapi.yaml` exists in the router, so the
//! hand-written spec cannot silently drift from the code.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_yaml_ng::Value;
use tower::ServiceExt;

const SPEC: &str = include_str!("../../schemas/openapi.yaml");
const METHODS: [&str; 4] = ["get", "post", "put", "delete"];

/// Fills `{game}`-style path parameters with a value of the right shape.
fn fill(path: &str) -> String {
    path.replace("{hash}", &"0".repeat(64))
        .replace("{game}", "0190f5b2-0000-7000-8000-000000000000")
        .replace("{version}", "0190f5b2-0000-7000-8000-000000000001")
        .replace("{id}", "0190f5b2-0000-7000-8000-000000000002")
}

#[tokio::test]
async fn every_documented_endpoint_exists() {
    let dir = tempfile::tempdir().unwrap();
    let server = firekeeper_server::open(dir.path(), true).await.unwrap();
    let spec: Value = serde_yaml_ng::from_str(SPEC).unwrap();
    let paths = spec["paths"].as_mapping().unwrap();
    let mut checked = 0;
    for (path, item) in paths {
        let path = path.as_str().unwrap();
        for method in METHODS {
            if item.get(method).is_none() {
                continue;
            }
            let request = Request::builder()
                .method(method.to_uppercase().as_str())
                .uri(fill(path))
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap();
            let response = server.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            // A route that does not exist answers 404 or 405 with an empty
            // body; our handlers always answer with a JSON body.
            let missing = (status == StatusCode::NOT_FOUND
                || status == StatusCode::METHOD_NOT_ALLOWED)
                && body.is_empty();
            assert!(
                !missing,
                "{} {path} is documented but not routed",
                method.to_uppercase()
            );
            checked += 1;
        }
    }
    assert!(checked >= 16, "only {checked} endpoints checked");
}

//! A real server on a loopback port, set up and with one paired device.
//! Loopback only: nothing leaves this machine.

#![allow(clippy::unwrap_used, clippy::expect_used, dead_code, missing_docs)]

use std::time::Duration;

use firekeeper_core::Os;
use firekeeper_storage_server::{ServerStorage, pair};
use serde_json::{Value, json};

pub const PASSWORD: &str = "correct horse battery";

/// A running test server. Stops when dropped.
pub struct TestServer {
    pub url: String,
    pub session: String,
    handle: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl TestServer {
    /// Starts a server, sets the owner password and logs in.
    pub async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let options = firekeeper_server::Options {
            insecure_local: true,
            blob_grace: Duration::ZERO,
        };
        let server = firekeeper_server::open_with(dir.path(), &options)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = server.router;
        let handle = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let client = reqwest::Client::new();
        let setup = client
            .post(format!("{url}/api/v1/setup"))
            .json(&json!({ "token": server.setup_token.unwrap(), "password": PASSWORD }))
            .send()
            .await
            .unwrap();
        assert!(setup.status().is_success());
        let login: Value = client
            .post(format!("{url}/api/v1/owner/login"))
            .json(&json!({ "password": PASSWORD }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        Self {
            url,
            session: login["session"].as_str().unwrap().to_owned(),
            handle,
            _dir: dir,
        }
    }

    /// A fresh pairing code from the owner.
    pub async fn code(&self) -> String {
        let body: Value = reqwest::Client::new()
            .post(format!("{}/api/v1/pair/start", self.url))
            .bearer_auth(&self.session)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        body["code"].as_str().unwrap().to_owned()
    }

    /// Pairs a new device and returns a backend for it.
    pub async fn device(&self, name: &str) -> (ServerStorage, String, String) {
        let pairing = pair(&self.url, &self.code().await, name, Os::Linux)
            .await
            .unwrap();
        let storage = ServerStorage::new(&self.url, pairing.token.clone()).unwrap();
        (storage, pairing.device_id.to_string(), pairing.token)
    }
}

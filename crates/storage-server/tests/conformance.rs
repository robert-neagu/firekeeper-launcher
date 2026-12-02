//! The server backend passes the shared storage conformance suite, over
//! real HTTP to a server on a loopback port.

mod common;

use common::TestServer;
use firekeeper_storage_server::ServerStorage;

async fn make() -> (ServerStorage, TestServer) {
    let server = TestServer::start().await;
    let (storage, _, _) = server.device("conformance").await;
    (storage, server)
}

firekeeper_core::storage_conformance!(async make);

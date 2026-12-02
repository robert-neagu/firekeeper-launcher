//! The Firekeeper server: device pairing, save versions and blobs over
//! HTTP, backed by SQLite and a blob folder.
//!
//! The binary (`firekeeper-server`) reads its config and calls [`open`];
//! tests call [`open`] directly and drive the router in memory.

pub mod api;
pub mod auth;
pub mod locks;
pub mod maintenance;
pub mod storage;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

/// Why the server could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The data folder could not be created.
    #[error("cannot create the data folder {path}: {source}")]
    DataDir {
        /// The folder.
        path: String,
        /// Why.
        source: std::io::Error,
    },
    /// The database could not be opened.
    #[error("cannot open the database: {0}")]
    Database(#[from] sqlx::Error),
    /// A migration failed.
    #[error("cannot migrate the database: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// Auth state could not be loaded.
    #[error(transparent)]
    Auth(#[from] auth::AuthError),
    /// Storage could not be opened.
    #[error(transparent)]
    Storage(#[from] firekeeper_core::Error),
}

/// A ready server.
pub struct Server {
    /// The HTTP routes.
    pub router: axum::Router,
    /// The one-time setup token, if the server has no owner yet.
    pub setup_token: Option<String>,
    /// The storage, for the maintenance job.
    pub storage: Arc<storage::SqliteStorage>,
}

/// Server settings that are not about where it listens.
#[derive(Debug, Clone)]
pub struct Options {
    /// Allow setup, login and pairing over plain HTTP (LAN testing only).
    pub insecure_local: bool,
    /// How long an uploaded blob that no version uses is kept before
    /// cleanup may remove it.
    pub blob_grace: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            insecure_local: false,
            blob_grace: storage::DEFAULT_GRACE_PERIOD,
        }
    }
}

/// Opens (creating if needed) the database and blob folder in `data_dir`,
/// runs migrations, and builds the router.
pub async fn open(data_dir: &Path, insecure_local: bool) -> Result<Server, StartError> {
    let options = Options {
        insecure_local,
        ..Options::default()
    };
    open_with(data_dir, &options).await
}

/// Like [`open`], with every option.
pub async fn open_with(data_dir: &Path, options: &Options) -> Result<Server, StartError> {
    let insecure_local = options.insecure_local;
    let blob_grace = options.blob_grace;
    std::fs::create_dir_all(data_dir).map_err(|source| StartError::DataDir {
        path: data_dir.display().to_string(),
        source,
    })?;
    let options = SqliteConnectOptions::new()
        .filename(data_dir.join("firekeeper.db"))
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    let (auth, setup_token) = auth::Auth::init(pool.clone()).await?;
    let storage =
        storage::SqliteStorage::new(pool, data_dir, auth::OWNER)?.with_grace_period(blob_grace);
    let storage = Arc::new(storage);
    let state = api::AppState {
        storage: storage.clone(),
        auth: Arc::new(auth),
        insecure_local,
        locks: Arc::new(locks::Locks::default()),
    };
    Ok(Server {
        router: api::router(state),
        setup_token,
        storage,
    })
}

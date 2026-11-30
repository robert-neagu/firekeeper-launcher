//! The error type shared by every module trait.

/// Errors returned by module traits and the registry.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Something that was asked for does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// A module with this ID is already registered.
    #[error("a module with id {0:?} is already registered")]
    DuplicateId(String),
    /// The operation would break a safety rule, such as deleting a pinned
    /// version or the current head.
    #[error("not allowed: {0}")]
    NotAllowed(String),
    /// Input or stored data is malformed or inconsistent.
    #[error("invalid data: {0}")]
    InvalidData(String),
    /// A service the module depends on (a server, a host API) cannot be reached.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// A path template could not be resolved.
    #[error(transparent)]
    Template(#[from] crate::TemplateError),
    /// A filesystem or I/O error.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A module-specific error that fits none of the above.
    #[error(transparent)]
    Other(Box<dyn std::error::Error + Send + Sync>),
}

/// `Result` with [`Error`] as the default error type.
pub type Result<T, E = Error> = std::result::Result<T, E>;

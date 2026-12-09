//! The single error type returned across `qr-core`. Backend crates map
//! their driver errors into these; the web layer maps these to HTTP
//! responses (see `qr-web`), decided once so every handler agrees.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("not found")]
    NotFound,

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("invalid input: {0}")]
    Invalid(String),

    #[error("unauthorized")]
    Unauthorized,

    #[error("forbidden")]
    Forbidden,

    /// A backend/storage failure. The string is for logs, not end users.
    #[error("storage error: {0}")]
    Storage(String),
}

pub type Result<T> = std::result::Result<T, Error>;

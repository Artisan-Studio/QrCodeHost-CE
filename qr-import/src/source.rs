//! The seam between "where the PHP data comes from" and the pure transform.
//!
//! [`SourceReader`] returns plain structs holding the columns exactly as
//! stored (HTML-encoded strings, naive datetime text, free-form `state` /
//! `format` / `type` strings). No decision is taken here.

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RawUser {
    pub id: i64,
    pub username: String,
    /// bcrypt (`$2y$`) from PHP `password_hash`.
    pub password: String,
    /// `super` | `admin` | `user` (anything else is tolerated).
    pub user_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RawDynamic {
    pub id: i64,
    pub id_owner: Option<i64>,
    /// htmlspecialchars-encoded.
    pub filename: String,
    pub identifier: String,
    /// htmlspecialchars-encoded.
    pub link: String,
    pub format: Option<String>,
    pub state: Option<String>,
    pub scan: Option<i64>,
    /// Naive MySQL DATETIME as text (`YYYY-MM-DD HH:MM:SS`).
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub created_by: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RawStatic {
    pub id: i64,
    pub id_owner: Option<i64>,
    /// htmlspecialchars-encoded.
    pub filename: String,
    /// `text`, `email`, ... `2fa`.
    pub kind: String,
    /// htmlspecialchars-encoded HTML *display* fragment (NOT the payload).
    pub content: String,
    pub format: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub created_by: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SourceData {
    pub users: Vec<RawUser>,
    pub dynamic: Vec<RawDynamic>,
    pub statics: Vec<RawStatic>,
}

/// Reads the whole PHP dataset. Implementations must never write to the
/// source.
#[async_trait]
pub trait SourceReader: Send + Sync {
    async fn read_all(&self) -> Result<SourceData>;
}

/// In-memory source (tests, and a handy way to replay a fixture).
#[derive(Debug, Clone, Default)]
pub struct MemorySource(pub SourceData);

#[async_trait]
impl SourceReader for MemorySource {
    async fn read_all(&self) -> Result<SourceData> {
        Ok(self.0.clone())
    }
}

//! Cache for DERIVED artifacts (rendered images). Never the source of
//! truth — the DB row is. Keys are content hashes; no user-controlled
//! path component ever exists.

use crate::{model::TenantContext, Result};
use async_trait::async_trait;

/// Hex digest of (payload + render options + format). Opaque to callers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArtifactKey(pub String);

#[async_trait]
pub trait ArtifactStorage: Send + Sync {
    async fn get_cached(&self, ctx: &TenantContext, key: &ArtifactKey) -> Result<Option<Vec<u8>>>;
    async fn put_cached(&self, ctx: &TenantContext, key: &ArtifactKey, bytes: &[u8]) -> Result<()>;
}

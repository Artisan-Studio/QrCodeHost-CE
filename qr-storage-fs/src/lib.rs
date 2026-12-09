//! Filesystem cache for derived artifacts. Paths are derived solely from
//! the tenant id and a validated hex key: `root/<tenant_id>/<key[0..2]>/<key>`.

use async_trait::async_trait;
use qr_core::{ArtifactKey, ArtifactStorage, Error, Result, TenantContext};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone)]
pub struct FsArtifactStorage {
    root: PathBuf,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl FsArtifactStorage {
    /// The root directory is created lazily on first write.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn validate(key: &ArtifactKey) -> Result<&str> {
        let k = key.0.as_str();
        if k.len() == 64 && k.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(k)
        } else {
            Err(Error::Invalid("invalid artifact key".into()))
        }
    }

    fn path_for(&self, ctx: &TenantContext, key: &ArtifactKey) -> Result<(PathBuf, PathBuf)> {
        let k = Self::validate(key)?;
        // i64 Display yields only digits (and a leading '-'), never a separator.
        let dir = self.root.join(ctx.tenant_id.to_string()).join(&k[0..2]);
        let file = dir.join(k);
        Ok((dir, file))
    }
}

fn io_err(e: std::io::Error) -> Error {
    Error::Storage(format!("artifact io: {e}"))
}

#[async_trait]
impl ArtifactStorage for FsArtifactStorage {
    async fn get_cached(&self, ctx: &TenantContext, key: &ArtifactKey) -> Result<Option<Vec<u8>>> {
        let (_, file) = self.path_for(ctx, key)?;
        match tokio::fs::read(&file).await {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_err(e)),
        }
    }

    async fn put_cached(&self, ctx: &TenantContext, key: &ArtifactKey, bytes: &[u8]) -> Result<()> {
        let (dir, file) = self.path_for(ctx, key)?;
        tokio::fs::create_dir_all(&dir).await.map_err(io_err)?;
        let tmp = dir.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        if let Err(e) = tokio::fs::write(&tmp, bytes).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(io_err(e));
        }
        if let Err(e) = tokio::fs::rename(&tmp, &file).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(io_err(e));
        }
        Ok(())
    }

    async fn delete_cached(&self, ctx: &TenantContext, key: &ArtifactKey) -> Result<()> {
        let (_, file) = self.path_for(ctx, key)?;
        match tokio::fs::remove_file(&file).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qr_core::{Role, TenantId, UserId};

    fn ctx(t: i64) -> TenantContext {
        TenantContext {
            tenant_id: TenantId(t),
            actor: UserId(1),
            role: Role::Member,
        }
    }
    fn key(c: char) -> ArtifactKey {
        ArtifactKey(c.to_string().repeat(64))
    }

    #[tokio::test]
    async fn round_trip_miss_and_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let s = FsArtifactStorage::new(d.path().join("nested/root"));
        let (c, k) = (ctx(1), key('a'));
        assert_eq!(s.get_cached(&c, &k).await.unwrap(), None);
        s.put_cached(&c, &k, b"one").await.unwrap();
        assert_eq!(s.get_cached(&c, &k).await.unwrap().unwrap(), b"one");
        s.put_cached(&c, &k, b"two").await.unwrap();
        assert_eq!(s.get_cached(&c, &k).await.unwrap().unwrap(), b"two");
        assert!(d.path().join("nested/root/1/aa").join(&k.0).is_file());
    }

    #[tokio::test]
    async fn delete_is_idempotent_and_tenant_scoped() {
        let d = tempfile::tempdir().unwrap();
        let s = FsArtifactStorage::new(d.path());
        let k = key('b');
        s.put_cached(&ctx(1), &k, b"x").await.unwrap();
        s.put_cached(&ctx(2), &k, b"y").await.unwrap();
        s.delete_cached(&ctx(1), &k).await.unwrap();
        assert_eq!(s.get_cached(&ctx(1), &k).await.unwrap(), None);
        assert_eq!(s.get_cached(&ctx(2), &k).await.unwrap().unwrap(), b"y");
        s.delete_cached(&ctx(1), &k).await.unwrap(); // already gone
        assert!(s
            .delete_cached(&ctx(1), &ArtifactKey("../x".into()))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn bad_keys_rejected() {
        let d = tempfile::tempdir().unwrap();
        let s = FsArtifactStorage::new(d.path());
        let bad = [
            "../../etc/passwd".to_string(),
            "abc".to_string(),
            "A".repeat(64),
            String::new(),
            format!("{}/", "a".repeat(63)),
            "a".repeat(65),
        ];
        for b in bad {
            let k = ArtifactKey(b);
            assert!(matches!(
                s.get_cached(&ctx(1), &k).await,
                Err(Error::Invalid(_))
            ));
            assert!(matches!(
                s.put_cached(&ctx(1), &k, b"x").await,
                Err(Error::Invalid(_))
            ));
        }
    }

    #[tokio::test]
    async fn tenants_isolated() {
        let d = tempfile::tempdir().unwrap();
        let s = FsArtifactStorage::new(d.path());
        let k = key('b');
        s.put_cached(&ctx(1), &k, b"t1").await.unwrap();
        assert_eq!(s.get_cached(&ctx(2), &k).await.unwrap(), None);
        s.put_cached(&ctx(2), &k, b"t2").await.unwrap();
        assert_eq!(s.get_cached(&ctx(1), &k).await.unwrap().unwrap(), b"t1");
        assert_eq!(s.get_cached(&ctx(2), &k).await.unwrap().unwrap(), b"t2");
    }
}

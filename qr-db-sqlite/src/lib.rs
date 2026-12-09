//! SQLite backend (Community Edition) for the `qr-core` repository traits.
//!
//! All SQL lives here. Every query is parameterised; sort columns come only
//! from allow-listed enums mapped to literal column names; LIKE patterns are
//! bound with wildcards escaped. Every tenant-owned query is scoped by
//! `ctx.tenant_id`.
//!
//! Timestamps are stored as fixed-width RFC3339 UTC text
//! (`2026-01-02T03:04:05.123456Z`) so text order is chronological order.
//!
//! For tests that need a second tenant, see [`SqliteBackend::create_tenant`].

mod domain;
mod identity;
pub mod import;
mod qrcode;
mod scan;

use chrono::{DateTime, Utc};
use qr_core::{Error, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;
use std::time::Duration;

/// Embedded migrations in apply order: `(version, sql)`.
pub static MIGRATIONS: &[(&str, &str)] = &[
    ("0001_init", include_str!("../migrations/0001_init.sql")),
    (
        "0002_remember_tenant",
        include_str!("../migrations/0002_remember_tenant.sql"),
    ),
    (
        "0003_tenant_scan_notice",
        include_str!("../migrations/0003_tenant_scan_notice.sql"),
    ),
    (
        "0004_domains",
        include_str!("../migrations/0004_domains.sql"),
    ),
    (
        "0005_scan_meta",
        include_str!("../migrations/0005_scan_meta.sql"),
    ),
    (
        "0006_auth_tokens",
        include_str!("../migrations/0006_auth_tokens.sql"),
    ),
];

/// The embedded migrations, for the module-system composer.
pub fn migrations() -> &'static [(&'static str, &'static str)] {
    MIGRATIONS
}

/// Applies any not-yet-applied `migrations` in order, each in its own
/// transaction, recording them in `_qr_migrations`. Idempotent.
pub async fn run_migrations(pool: &SqlitePool, migrations: &[(&str, &str)]) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS _qr_migrations (version TEXT PRIMARY KEY, applied_at TEXT NOT NULL)",
    )
    .execute(pool)
    .await
    .map_err(db_err)?;
    for (version, sql) in migrations {
        let mut tx = pool.begin().await.map_err(db_err)?;
        let done: Option<(String,)> =
            sqlx::query_as("SELECT version FROM _qr_migrations WHERE version = ?")
                .bind(*version)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
        if done.is_some() {
            continue;
        }
        sqlx::raw_sql(sql).execute(&mut *tx).await.map_err(db_err)?;
        sqlx::query("INSERT INTO _qr_migrations (version, applied_at) VALUES (?, ?)")
            .bind(*version)
            .bind(ts(Utc::now()))
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
    }
    Ok(())
}

/// SQLite implementation of all repository traits.
#[derive(Clone)]
pub struct SqliteBackend {
    pool: SqlitePool,
}

impl SqliteBackend {
    /// Opens (creating if missing) the database at `url` (`sqlite://path` or
    /// a bare path), with WAL, foreign keys and a busy timeout. Does NOT
    /// migrate; call [`SqliteBackend::migrate`].
    pub async fn connect(url: &str) -> Result<Self> {
        let opts = SqliteConnectOptions::from_str(url)
            .map_err(|e| Error::Storage(e.to_string()))?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await
            .map_err(db_err)?;
        Ok(Self { pool })
    }

    /// Migrated, private, in-memory database (single connection, so the
    /// in-memory DB is never dropped or split).
    pub async fn connect_in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")
            .map_err(|e| Error::Storage(e.to_string()))?
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(opts)
            .await
            .map_err(db_err)?;
        let b = Self { pool };
        b.migrate().await?;
        Ok(b)
    }

    /// Runs the embedded migrations.
    pub async fn migrate(&self) -> Result<()> {
        run_migrations(&self.pool, MIGRATIONS).await
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Test/admin constructor: creates an extra tenant (CE has just one; the
    /// conformance suite uses this to prove cross-tenant isolation).
    pub async fn create_tenant(&self, slug: &str) -> Result<qr_core::Tenant> {
        let now = Utc::now();
        let res =
            sqlx::query("INSERT INTO tenants (slug, status, created_at) VALUES (?, 'active', ?)")
                .bind(slug)
                .bind(ts(now))
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        Ok(qr_core::Tenant {
            id: qr_core::TenantId(res.last_insert_rowid()),
            slug: slug.to_owned(),
            status: qr_core::TenantStatus::Active,
            scan_notice: qr_core::ScanNotice::None,
            created_at: now,
        })
    }
}

pub(crate) fn db_err(e: sqlx::Error) -> Error {
    if let sqlx::Error::Database(d) = &e {
        if d.is_unique_violation() {
            return Error::Conflict(d.message().to_owned());
        }
    }
    Error::Storage(e.to_string())
}

pub(crate) fn ts(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

pub(crate) fn parse_ts(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| Error::Storage(format!("bad timestamp {s:?}: {e}")))
}

/// Escapes LIKE wildcards so user text matches literally (`ESCAPE '\'`).
pub(crate) fn like_pattern(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('%');
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// (limit, offset, page, per_page) with sane clamping.
pub(crate) fn page_bounds(p: qr_core::Pagination) -> (i64, i64, u32, u32) {
    let per_page = p.per_page.clamp(1, 200);
    let page = p.page.max(1);
    (
        per_page as i64,
        (page as i64 - 1) * per_page as i64,
        page,
        per_page,
    )
}

pub(crate) fn total_pages(total: u64, per_page: u32) -> u32 {
    (total.div_ceil(per_page as u64) as u32).max(1)
}

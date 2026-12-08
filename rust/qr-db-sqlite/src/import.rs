//! Bulk import of pre-built rows (used by the one-time PHP -> Rust data
//! importer, `qr-import`).
//!
//! The importer decides *what* to import; this module owns *how* it is
//! written to SQLite. Everything runs in ONE transaction with bound
//! parameters, honours explicit `created_at` / `updated_at` / `scan_count` /
//! owner / creator values, and either commits or rolls back (dry run).
//! Rows are encoded exactly like the regular repositories encode them
//! (fixed-width RFC3339 UTC timestamps, JSON render options and static
//! content, the same enum spellings), so imported rows are indistinguishable
//! from normally created ones.
//!
//! Users and QR codes refer to each other through the *source* (PHP) user
//! ids; the new ids are assigned by SQLite and returned in
//! [`ImportOutcome`].

use crate::{db_err, ts, SqliteBackend};
use chrono::{DateTime, Utc};
use qr_core::{Error, QrKind, QrcodeId, RenderOptions, Result, Role, TenantId, UserId};
use std::collections::HashMap;

/// Which source table a QR code row came from (the PHP app kept dynamic and
/// static codes in separate tables with separate id spaces).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceTable {
    Dynamic,
    Static,
}

impl SourceTable {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceTable::Dynamic => "dynamic",
            SourceTable::Static => "static",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportUser {
    /// The user's id in the source database.
    pub source_id: i64,
    pub username: String,
    pub email: Option<String>,
    /// Stored verbatim (a legacy bcrypt hash is fine: login upgrades it).
    pub password_hash: String,
    pub role: Role,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportQrcode {
    pub source_table: SourceTable,
    pub source_id: i64,
    /// Source id of the owning user; `None` = shared.
    pub owner_source_id: Option<i64>,
    /// Source id of the creating user. `None` is only valid when the batch
    /// has no users at all (the audit column is then 0).
    pub created_by_source_id: Option<i64>,
    pub label: String,
    pub render: RenderOptions,
    /// `Dynamic.scan_count` is honoured; `domain_id` is stored as given.
    pub kind: QrKind,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportBatch {
    pub users: Vec<ImportUser>,
    pub qrcodes: Vec<ImportQrcode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportOutcome {
    /// `false` for a dry run (everything was rolled back; the ids below are
    /// the ones the rows would have received).
    pub committed: bool,
    pub tenant_id: TenantId,
    /// `(source user id, new user id)` in batch order.
    pub user_ids: Vec<(i64, UserId)>,
    /// `(source table, source id, new id)` in batch order.
    pub qrcode_ids: Vec<(SourceTable, i64, QrcodeId)>,
}

/// What a target database already holds (apart from the seeded tenant).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetContents {
    pub users: u64,
    pub qrcodes: u64,
}

impl TargetContents {
    pub fn is_empty(&self) -> bool {
        self.users == 0 && self.qrcodes == 0
    }
}

fn jerr(e: serde_json::Error) -> Error {
    Error::Storage(format!("json: {e}"))
}

fn role_str(r: Role) -> &'static str {
    match r {
        Role::Super => "super",
        Role::Admin => "admin",
        Role::Member => "member",
    }
}

async fn contents(conn: &mut sqlx::SqliteConnection) -> Result<TargetContents> {
    let (users,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *conn)
        .await
        .map_err(db_err)?;
    let (qrcodes,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM qrcodes")
        .fetch_one(&mut *conn)
        .await
        .map_err(db_err)?;
    Ok(TargetContents {
        users: users as u64,
        qrcodes: qrcodes as u64,
    })
}

impl SqliteBackend {
    /// How many users / QR codes the (migrated) database already holds.
    pub async fn target_contents(&self) -> Result<TargetContents> {
        let mut conn = self.pool.acquire().await.map_err(db_err)?;
        contents(&mut conn).await
    }

    /// Writes `batch` into the default tenant in one transaction.
    ///
    /// * Refuses (`Error::Conflict`) when the database already has users or
    ///   QR codes, re-checked inside the transaction.
    /// * Ensures the default tenant exists (inside the transaction, so a
    ///   dry run leaves nothing behind).
    /// * `commit == false` rolls everything back and still returns the ids
    ///   the rows would have received.
    /// * Any failure (unique violation, dangling user reference, ...) rolls
    ///   back and returns the error; nothing is partially written.
    pub async fn import_batch(&self, batch: &ImportBatch, commit: bool) -> Result<ImportOutcome> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let have = contents(&mut tx).await?;
        if !have.is_empty() {
            return Err(Error::Conflict(format!(
                "target database is not empty ({} users, {} QR codes)",
                have.users, have.qrcodes
            )));
        }

        sqlx::query(
            "INSERT OR IGNORE INTO tenants (slug, status, created_at) VALUES ('default', 'active', ?)",
        )
        .bind(ts(Utc::now()))
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        let (tenant,): (i64,) = sqlx::query_as("SELECT id FROM tenants WHERE slug = 'default'")
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;

        let mut user_ids = Vec::with_capacity(batch.users.len());
        let mut by_source: HashMap<i64, i64> = HashMap::new();
        for u in &batch.users {
            let email = u
                .email
                .as_deref()
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(str::to_owned);
            let id = sqlx::query(
                "INSERT INTO users (tenant_id, username, username_lc, email, email_lc, password_hash, role, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(tenant)
            .bind(&u.username)
            .bind(u.username.trim().to_lowercase())
            .bind(&email)
            .bind(email.as_ref().map(|e| e.to_lowercase()))
            .bind(&u.password_hash)
            .bind(role_str(u.role))
            .bind(ts(u.created_at))
            .execute(&mut *tx)
            .await
            .map_err(|e| match db_err(e) {
                Error::Conflict(m) => Error::Conflict(format!(
                    "user {:?} (source id {}): {m}",
                    u.username, u.source_id
                )),
                o => o,
            })?
            .last_insert_rowid();
            if by_source.insert(u.source_id, id).is_some() {
                return Err(Error::Invalid(format!(
                    "duplicate source user id {}",
                    u.source_id
                )));
            }
            user_ids.push((u.source_id, UserId(id)));
        }

        let mut qrcode_ids = Vec::with_capacity(batch.qrcodes.len());
        for q in &batch.qrcodes {
            let owner = match q.owner_source_id {
                None => None,
                Some(s) => Some(*by_source.get(&s).ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} code {} refers to unknown source user {s}",
                        q.source_table.as_str(),
                        q.source_id
                    ))
                })?),
            };
            let created_by = match q.created_by_source_id {
                None if batch.users.is_empty() => 0,
                None => {
                    return Err(Error::Invalid(format!(
                        "{} code {} has no creator",
                        q.source_table.as_str(),
                        q.source_id
                    )))
                }
                Some(s) => *by_source.get(&s).ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} code {} was created by unknown source user {s}",
                        q.source_table.as_str(),
                        q.source_id
                    ))
                })?,
            };
            let kind = match &q.kind {
                QrKind::Dynamic(_) => "dynamic",
                QrKind::Static(_) => "static",
            };
            let id = sqlx::query(
                "INSERT INTO qrcodes (tenant_id, owner_user_id, label, render, kind, created_by, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(tenant)
            .bind(owner)
            .bind(&q.label)
            .bind(serde_json::to_string(&q.render).map_err(jerr)?)
            .bind(kind)
            .bind(created_by)
            .bind(ts(q.created_at))
            .bind(ts(q.updated_at))
            .execute(&mut *tx)
            .await
            .map_err(db_err)?
            .last_insert_rowid();
            match &q.kind {
                QrKind::Dynamic(d) => {
                    sqlx::query(
                        "INSERT INTO dynamic_qrcodes (qrcode_id, tenant_id, identifier, domain_id, target, state, scan_count) \
                         VALUES (?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(id)
                    .bind(tenant)
                    .bind(&d.identifier.0)
                    .bind(d.domain_id.map(|x| x.0))
                    .bind(d.target.as_str())
                    .bind(match d.state {
                        qr_core::QrState::Enabled => "enabled",
                        qr_core::QrState::Disabled => "disabled",
                    })
                    .bind(i64::try_from(d.scan_count).unwrap_or(i64::MAX))
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| match db_err(e) {
                        Error::Conflict(_) => Error::Conflict(format!(
                            "identifier {:?} (source id {}) is already in use",
                            d.identifier.0, q.source_id
                        )),
                        o => o,
                    })?;
                }
                QrKind::Static(c) => {
                    sqlx::query(
                        "INSERT INTO static_qrcodes (qrcode_id, tenant_id, content_type, content) VALUES (?, ?, ?, ?)",
                    )
                    .bind(id)
                    .bind(tenant)
                    .bind(c.content_type())
                    .bind(serde_json::to_string(c).map_err(jerr)?)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }
            }
            qrcode_ids.push((q.source_table, q.source_id, QrcodeId(id)));
        }

        if commit {
            tx.commit().await.map_err(db_err)?;
        } else {
            tx.rollback().await.map_err(db_err)?;
        }
        Ok(ImportOutcome {
            committed: commit,
            tenant_id: TenantId(tenant),
            user_ids,
            qrcode_ids,
        })
    }
}

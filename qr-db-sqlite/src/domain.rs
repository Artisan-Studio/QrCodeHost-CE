//! Domain repository.

use crate::qrcode::check_owner;
use crate::{db_err, parse_ts, ts, SqliteBackend};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use qr_core::*;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

const COLS: &str =
    "id, tenant_id, owner_user_id, fqdn, kind, status, verification_txt, verified_at, created_at";

fn kind_str(k: DomainKind) -> &'static str {
    match k {
        DomainKind::Custom => "custom",
        DomainKind::Linked => "linked",
    }
}

fn status_str(s: DomainStatus) -> &'static str {
    match s {
        DomainStatus::Pending => "pending",
        DomainStatus::Verifying => "verifying",
        DomainStatus::Active => "active",
        DomainStatus::Failed => "failed",
        DomainStatus::Removed => "removed",
    }
}

fn from_row(r: &SqliteRow) -> Result<Domain> {
    let kind = match r.try_get::<String, _>("kind").map_err(db_err)?.as_str() {
        "custom" => DomainKind::Custom,
        "linked" => DomainKind::Linked,
        o => return Err(Error::Storage(format!("bad domain kind {o:?}"))),
    };
    let status = match r.try_get::<String, _>("status").map_err(db_err)?.as_str() {
        "pending" => DomainStatus::Pending,
        "verifying" => DomainStatus::Verifying,
        "active" => DomainStatus::Active,
        "failed" => DomainStatus::Failed,
        "removed" => DomainStatus::Removed,
        o => return Err(Error::Storage(format!("bad domain status {o:?}"))),
    };
    Ok(Domain {
        id: DomainId(r.try_get("id").map_err(db_err)?),
        tenant_id: TenantId(r.try_get("tenant_id").map_err(db_err)?),
        owner_user_id: UserId(r.try_get("owner_user_id").map_err(db_err)?),
        fqdn: r.try_get("fqdn").map_err(db_err)?,
        kind,
        status,
        verification_txt: r.try_get("verification_txt").map_err(db_err)?,
        verified_at: r
            .try_get::<Option<String>, _>("verified_at")
            .map_err(db_err)?
            .as_deref()
            .map(parse_ts)
            .transpose()?,
        created_at: parse_ts(&r.try_get::<String, _>("created_at").map_err(db_err)?)?,
    })
}

/// A dynamic code may be parked only on a live domain of its own tenant.
pub(crate) async fn check_domain(
    conn: &mut SqliteConnection,
    ctx: &TenantContext,
    domain: Option<DomainId>,
) -> Result<()> {
    let Some(d) = domain else { return Ok(()) };
    let found: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM domains WHERE id = ? AND tenant_id = ? AND status <> 'removed'",
    )
    .bind(d.0)
    .bind(ctx.tenant_id.0)
    .fetch_optional(conn)
    .await
    .map_err(db_err)?;
    match found {
        Some(_) => Ok(()),
        None => Err(Error::Invalid(
            "domain is not a domain of this tenant".into(),
        )),
    }
}

/// The active domain answering for `host`, as (domain id, tenant id).
pub(crate) async fn active_for_host(
    b: &SqliteBackend,
    host: Option<&str>,
) -> Result<Option<(i64, i64)>> {
    let Some(fqdn) = host.and_then(normalize_fqdn) else {
        return Ok(None);
    };
    sqlx::query_as("SELECT id, tenant_id FROM domains WHERE fqdn = ? AND status = 'active'")
        .bind(fqdn)
        .fetch_optional(&b.pool)
        .await
        .map_err(db_err)
}

#[async_trait]
impl DomainRepository for SqliteBackend {
    async fn create(&self, ctx: &TenantContext, new: NewDomain) -> Result<Domain> {
        let fqdn = normalize_fqdn(&new.fqdn)
            .ok_or_else(|| Error::Invalid("not a valid domain name".into()))?;
        let mut conn = self.pool.acquire().await.map_err(db_err)?;
        check_owner(&mut conn, ctx, Some(new.owner_user_id)).await?;
        let id = sqlx::query(
            "INSERT INTO domains (tenant_id, owner_user_id, fqdn, kind, status, verification_txt, created_at) \
             VALUES (?, ?, ?, ?, 'pending', ?, ?)",
        )
        .bind(ctx.tenant_id.0)
        .bind(new.owner_user_id.0)
        .bind(&fqdn)
        .bind(kind_str(new.kind))
        .bind(&new.verification_txt)
        .bind(ts(Utc::now()))
        .execute(&mut *conn)
        .await
        .map_err(|e| match db_err(e) {
            Error::Conflict(_) => Error::Conflict("domain already registered".into()),
            o => o,
        })?
        .last_insert_rowid();
        drop(conn);
        DomainRepository::get(self, ctx, DomainId(id))
            .await?
            .ok_or(Error::NotFound)
    }

    async fn get(&self, ctx: &TenantContext, id: DomainId) -> Result<Option<Domain>> {
        let row = sqlx::query(&format!(
            "SELECT {COLS} FROM domains WHERE id = ? AND tenant_id = ?"
        ))
        .bind(id.0)
        .bind(ctx.tenant_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.as_ref().map(from_row).transpose()
    }

    async fn list(&self, ctx: &TenantContext) -> Result<Vec<Domain>> {
        let rows = sqlx::query(&format!(
            "SELECT {COLS} FROM domains WHERE tenant_id = ? ORDER BY fqdn, id"
        ))
        .bind(ctx.tenant_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter().map(from_row).collect()
    }

    async fn find_active_by_fqdn(&self, fqdn: &str) -> Result<Option<Domain>> {
        let Some(fqdn) = normalize_fqdn(fqdn) else {
            return Ok(None);
        };
        let row = sqlx::query(&format!(
            "SELECT {COLS} FROM domains WHERE fqdn = ? AND status = 'active'"
        ))
        .bind(fqdn)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.as_ref().map(from_row).transpose()
    }

    async fn set_domain_status(
        &self,
        id: DomainId,
        status: DomainStatus,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let r = sqlx::query(
            "UPDATE domains SET status = ?, \
             verified_at = CASE WHEN ? = 'active' THEN COALESCE(verified_at, ?) ELSE verified_at END \
             WHERE id = ?",
        )
        .bind(status_str(status))
        .bind(status_str(status))
        .bind(ts(at))
        .bind(id.0)
        .execute(&self.pool)
        .await
        .map_err(|e| match db_err(e) {
            Error::Conflict(_) => Error::Conflict("domain already registered".into()),
            o => o,
        })?;
        if r.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

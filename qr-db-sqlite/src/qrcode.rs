//! QR code and resolver repositories.
//!
//! Visibility rule (enforced in every method): Super sees everything in its
//! tenant; Admin/Member see rows whose owner is the actor or NULL. Rows of
//! other tenants do not exist as far as any method is concerned.
//!
//! * `get`: not found / other tenant / not visible -> `Ok(None)`.
//! * `update` / `delete`: missing or other tenant -> `NotFound`; exists in the
//!   tenant but not visible to a non-super actor -> `Forbidden`.
//! * Owner assignment: Super/Admin may assign any user of the tenant (or
//!   clear); a Member may only set themself or clear (else `Forbidden`). An
//!   owner outside the tenant is `Invalid`.

use crate::{db_err, like_pattern, page_bounds, parse_ts, total_pages, ts, SqliteBackend};
use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use qr_core::*;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::HashMap;
use url::Url;

const SELECT_QR: &str = "SELECT q.id, q.tenant_id, q.owner_user_id, q.label, q.render, q.kind, q.created_by, \
    q.created_at, q.updated_at, d.identifier, d.domain_id, d.target, d.state, d.scan_count, s.content \
    FROM qrcodes q \
    LEFT JOIN dynamic_qrcodes d ON d.qrcode_id = q.id \
    LEFT JOIN static_qrcodes s ON s.qrcode_id = q.id";

fn jerr(e: serde_json::Error) -> Error {
    Error::Storage(format!("json: {e}"))
}

fn qr_from_row(r: &SqliteRow) -> Result<Qrcode> {
    let kind: String = r.try_get("kind").map_err(db_err)?;
    let kind = match kind.as_str() {
        "dynamic" => {
            let target: String = r.try_get("target").map_err(db_err)?;
            let state: String = r.try_get("state").map_err(db_err)?;
            let scan: i64 = r.try_get("scan_count").map_err(db_err)?;
            QrKind::Dynamic(Dynamic {
                identifier: Identifier(r.try_get("identifier").map_err(db_err)?),
                domain_id: r
                    .try_get::<Option<i64>, _>("domain_id")
                    .map_err(db_err)?
                    .map(DomainId),
                target: Url::parse(&target)
                    .map_err(|e| Error::Storage(format!("bad stored url: {e}")))?,
                state: parse_state(&state)?,
                scan_count: scan.max(0) as u64,
            })
        }
        "static" => {
            let c: String = r.try_get("content").map_err(db_err)?;
            QrKind::Static(serde_json::from_str(&c).map_err(jerr)?)
        }
        o => return Err(Error::Storage(format!("bad kind {o:?}"))),
    };
    let render: String = r.try_get("render").map_err(db_err)?;
    Ok(Qrcode {
        id: QrcodeId(r.try_get("id").map_err(db_err)?),
        tenant_id: TenantId(r.try_get("tenant_id").map_err(db_err)?),
        owner_user_id: r
            .try_get::<Option<i64>, _>("owner_user_id")
            .map_err(db_err)?
            .map(UserId),
        label: r.try_get("label").map_err(db_err)?,
        render: serde_json::from_str(&render).map_err(jerr)?,
        kind,
        created_by: UserId(r.try_get("created_by").map_err(db_err)?),
        created_at: parse_ts(&r.try_get::<String, _>("created_at").map_err(db_err)?)?,
        updated_at: parse_ts(&r.try_get::<String, _>("updated_at").map_err(db_err)?)?,
    })
}

fn state_str(s: QrState) -> &'static str {
    match s {
        QrState::Enabled => "enabled",
        QrState::Disabled => "disabled",
    }
}

fn parse_state(s: &str) -> Result<QrState> {
    match s {
        "enabled" => Ok(QrState::Enabled),
        "disabled" => Ok(QrState::Disabled),
        o => Err(Error::Storage(format!("bad state {o:?}"))),
    }
}

fn visible(ctx: &TenantContext, owner: Option<UserId>) -> bool {
    ctx.is_super() || owner.is_none() || owner == Some(ctx.actor)
}

/// Appends ` AND (q.owner_user_id = ? OR q.owner_user_id IS NULL)` for non-super.
fn push_visibility(qb: &mut QueryBuilder<'_, Sqlite>, ctx: &TenantContext) {
    if !ctx.is_super() {
        qb.push(" AND (q.owner_user_id = ")
            .push_bind(ctx.actor.0)
            .push(" OR q.owner_user_id IS NULL)");
    }
}

async fn fetch_qr(
    conn: &mut SqliteConnection,
    ctx: &TenantContext,
    id: QrcodeId,
) -> Result<Option<Qrcode>> {
    let sql = format!("{SELECT_QR} WHERE q.id = ? AND q.tenant_id = ?");
    let row = sqlx::query(&sql)
        .bind(id.0)
        .bind(ctx.tenant_id.0)
        .fetch_optional(conn)
        .await
        .map_err(db_err)?;
    row.as_ref().map(qr_from_row).transpose()
}

pub(crate) async fn check_owner(
    conn: &mut SqliteConnection,
    ctx: &TenantContext,
    owner: Option<UserId>,
) -> Result<()> {
    let Some(o) = owner else { return Ok(()) };
    if ctx.role == Role::Member && o != ctx.actor {
        return Err(Error::Forbidden);
    }
    let found: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM users WHERE id = ? AND tenant_id = ?")
            .bind(o.0)
            .bind(ctx.tenant_id.0)
            .fetch_optional(conn)
            .await
            .map_err(db_err)?;
    if found.is_none() {
        return Err(Error::Invalid("owner is not a user of this tenant".into()));
    }
    Ok(())
}

#[async_trait]
impl QrcodeRepository for SqliteBackend {
    async fn create(&self, ctx: &TenantContext, new: NewQrcode) -> Result<Qrcode> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        check_owner(&mut tx, ctx, new.owner_user_id).await?;
        if let QrKind::Dynamic(d) = &new.kind {
            crate::domain::check_domain(&mut tx, ctx, d.domain_id).await?;
        }
        let now = ts(Utc::now());
        let kind = match &new.kind {
            QrKind::Dynamic(_) => "dynamic",
            QrKind::Static(_) => "static",
        };
        let id = sqlx::query(
            "INSERT INTO qrcodes (tenant_id, owner_user_id, label, render, kind, created_by, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(ctx.tenant_id.0)
        .bind(new.owner_user_id.map(|u| u.0))
        .bind(&new.label)
        .bind(serde_json::to_string(&new.render).map_err(jerr)?)
        .bind(kind)
        .bind(ctx.actor.0)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?
        .last_insert_rowid();
        match &new.kind {
            QrKind::Dynamic(d) => {
                sqlx::query(
                    "INSERT INTO dynamic_qrcodes (qrcode_id, tenant_id, identifier, domain_id, target, state, scan_count) \
                     VALUES (?, ?, ?, ?, ?, ?, 0)",
                )
                .bind(id)
                .bind(ctx.tenant_id.0)
                .bind(&d.identifier.0)
                .bind(d.domain_id.map(|x| x.0))
                .bind(d.target.as_str())
                .bind(state_str(d.state))
                .execute(&mut *tx)
                .await
                .map_err(|e| match db_err(e) {
                    Error::Conflict(_) => Error::Conflict("identifier already in use".into()),
                    o => o,
                })?;
            }
            QrKind::Static(c) => {
                sqlx::query(
                    "INSERT INTO static_qrcodes (qrcode_id, tenant_id, content_type, content) VALUES (?, ?, ?, ?)",
                )
                .bind(id)
                .bind(ctx.tenant_id.0)
                .bind(c.content_type())
                .bind(serde_json::to_string(c).map_err(jerr)?)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            }
        }
        let out = fetch_qr(&mut tx, ctx, QrcodeId(id))
            .await?
            .ok_or(Error::NotFound)?;
        tx.commit().await.map_err(db_err)?;
        Ok(out)
    }

    async fn get(&self, ctx: &TenantContext, id: QrcodeId) -> Result<Option<Qrcode>> {
        let mut conn = self.pool.acquire().await.map_err(db_err)?;
        Ok(fetch_qr(&mut conn, ctx, id)
            .await?
            .filter(|q| visible(ctx, q.owner_user_id)))
    }

    async fn list(&self, ctx: &TenantContext, q: &QrListQuery) -> Result<Page<Qrcode>> {
        let (limit, offset, page, per_page) = page_bounds(q.page);
        let (kind, detail_search) = match q.kind {
            KindFilter::Dynamic => (
                "dynamic",
                "d.identifier LIKE ? ESCAPE '\\' OR d.target LIKE ? ESCAPE '\\'",
            ),
            KindFilter::Static => (
                "static",
                "s.content_type LIKE ? ESCAPE '\\' OR s.content LIKE ? ESCAPE '\\'",
            ),
        };
        let pat = q
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(like_pattern);

        let filters = |qb: &mut QueryBuilder<'_, Sqlite>| {
            qb.push(" WHERE q.tenant_id = ")
                .push_bind(ctx.tenant_id.0)
                .push(" AND q.kind = ")
                .push_bind(kind);
            push_visibility(qb, ctx);
            if let Some(p) = &pat {
                qb.push(" AND (q.label LIKE ")
                    .push_bind(p.clone())
                    .push(" ESCAPE '\\' OR ");
                // One placeholder per `?` in the detail clause.
                let mut parts = detail_search.split('?');
                qb.push(parts.next().unwrap_or_default());
                for part in parts {
                    qb.push_bind(p.clone());
                    qb.push(part);
                }
                qb.push(")");
            }
        };

        let from = " FROM qrcodes q \
            LEFT JOIN dynamic_qrcodes d ON d.qrcode_id = q.id \
            LEFT JOIN static_qrcodes s ON s.qrcode_id = q.id";
        let mut cq = QueryBuilder::<Sqlite>::new(format!("SELECT COUNT(*){from}"));
        filters(&mut cq);
        let total: i64 = cq
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        // Column names are literals chosen from allow-listed enums only.
        let col = match q.sort_by {
            QrSortBy::Id => "q.id",
            QrSortBy::Label => "q.label COLLATE NOCASE",
            QrSortBy::CreatedAt => "q.created_at",
            QrSortBy::UpdatedAt => "q.updated_at",
            QrSortBy::ScanCount => "COALESCE(d.scan_count, 0)",
            QrSortBy::Owner => "q.owner_user_id",
            QrSortBy::Identifier => "d.identifier",
            QrSortBy::Target => "d.target",
            QrSortBy::ContentType => "s.content_type",
        };
        let dir = match q.sort_dir {
            SortDir::Asc => "ASC",
            SortDir::Desc => "DESC",
        };
        let mut lq = QueryBuilder::<Sqlite>::new(SELECT_QR);
        filters(&mut lq);
        lq.push(format!(" ORDER BY {col} {dir}, q.id ASC LIMIT "))
            .push_bind(limit)
            .push(" OFFSET ")
            .push_bind(offset);
        let rows = lq.build().fetch_all(&self.pool).await.map_err(db_err)?;
        let items = rows.iter().map(qr_from_row).collect::<Result<Vec<_>>>()?;
        let total = total as u64;
        Ok(Page {
            items,
            total,
            page,
            total_pages: total_pages(total, per_page),
        })
    }

    async fn update(
        &self,
        ctx: &TenantContext,
        id: QrcodeId,
        patch: QrcodePatch,
    ) -> Result<Qrcode> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let cur = fetch_qr(&mut tx, ctx, id).await?.ok_or(Error::NotFound)?;
        if !visible(ctx, cur.owner_user_id) {
            return Err(Error::Forbidden);
        }
        let is_dynamic = matches!(cur.kind, QrKind::Dynamic(_));
        if is_dynamic && patch.static_content.is_some() {
            return Err(Error::Invalid("static content on a dynamic code".into()));
        }
        if !is_dynamic && (patch.target.is_some() || patch.state.is_some()) {
            return Err(Error::Invalid("target/state on a static code".into()));
        }
        let owner = match patch.owner_user_id {
            Some(o) => {
                check_owner(&mut tx, ctx, o).await?;
                o
            }
            None => cur.owner_user_id,
        };
        let label = patch.label.unwrap_or(cur.label);
        let render = patch.render.unwrap_or(cur.render);
        sqlx::query(
            "UPDATE qrcodes SET owner_user_id = ?, label = ?, render = ?, updated_at = ? \
             WHERE id = ? AND tenant_id = ?",
        )
        .bind(owner.map(|u| u.0))
        .bind(&label)
        .bind(serde_json::to_string(&render).map_err(jerr)?)
        .bind(ts(Utc::now()))
        .bind(id.0)
        .bind(ctx.tenant_id.0)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        if let QrKind::Dynamic(d) = &cur.kind {
            let target = patch.target.unwrap_or_else(|| d.target.clone());
            let state = patch.state.unwrap_or(d.state);
            sqlx::query("UPDATE dynamic_qrcodes SET target = ?, state = ? WHERE qrcode_id = ? AND tenant_id = ?")
                .bind(target.as_str())
                .bind(state_str(state))
                .bind(id.0)
                .bind(ctx.tenant_id.0)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        } else if let Some(c) = &patch.static_content {
            sqlx::query(
                "UPDATE static_qrcodes SET content_type = ?, content = ? WHERE qrcode_id = ? AND tenant_id = ?",
            )
            .bind(c.content_type())
            .bind(serde_json::to_string(c).map_err(jerr)?)
            .bind(id.0)
            .bind(ctx.tenant_id.0)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        let out = fetch_qr(&mut tx, ctx, id).await?.ok_or(Error::NotFound)?;
        tx.commit().await.map_err(db_err)?;
        Ok(out)
    }

    async fn delete(&self, ctx: &TenantContext, id: QrcodeId) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let cur = fetch_qr(&mut tx, ctx, id).await?.ok_or(Error::NotFound)?;
        if !visible(ctx, cur.owner_user_id) {
            return Err(Error::Forbidden);
        }
        // Detail rows and scan events cascade.
        sqlx::query("DELETE FROM qrcodes WHERE id = ? AND tenant_id = ?")
            .bind(id.0)
            .bind(ctx.tenant_id.0)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    async fn recent_scans(
        &self,
        ctx: &TenantContext,
        id: QrcodeId,
        limit: u32,
    ) -> Result<Vec<ScanEvent>> {
        if QrcodeRepository::get(self, ctx, id).await?.is_none() {
            return Err(Error::NotFound);
        }
        let rows = sqlx::query(
            "SELECT id, qrcode_id, scanned_at, device, os, country, visitor FROM scan_events \
             WHERE qrcode_id = ? AND tenant_id = ? ORDER BY scanned_at DESC, id DESC LIMIT ?",
        )
        .bind(id.0)
        .bind(ctx.tenant_id.0)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter().map(crate::scan::event_from_row).collect()
    }

    async fn stats(&self, ctx: &TenantContext, today: NaiveDate) -> Result<DashboardStats> {
        let start = today - Duration::days(6);
        let (start_s, today_s) = (start.to_string(), today.to_string());

        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT q.kind, COUNT(*) FROM qrcodes q WHERE q.tenant_id = ",
        );
        qb.push_bind(ctx.tenant_id.0);
        push_visibility(&mut qb, ctx);
        qb.push(" GROUP BY q.kind");
        let rows: Vec<(String, i64)> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        let (mut dynamic, mut statik) = (0u64, 0u64);
        for (k, n) in rows {
            if k == "dynamic" {
                dynamic = n as u64;
            } else {
                statik = n as u64;
            }
        }

        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT COALESCE(SUM(d.scan_count), 0) FROM dynamic_qrcodes d \
             JOIN qrcodes q ON q.id = d.qrcode_id WHERE q.tenant_id = ",
        );
        qb.push_bind(ctx.tenant_id.0);
        push_visibility(&mut qb, ctx);
        let total_scans: i64 = qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT substr(q.created_at, 1, 10), q.kind, COUNT(*) FROM qrcodes q WHERE q.tenant_id = ",
        );
        qb.push_bind(ctx.tenant_id.0)
            .push(" AND substr(q.created_at, 1, 10) >= ")
            .push_bind(&start_s)
            .push(" AND substr(q.created_at, 1, 10) <= ")
            .push_bind(&today_s);
        push_visibility(&mut qb, ctx);
        qb.push(" GROUP BY 1, 2");
        let created: Vec<(String, String, i64)> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT substr(e.scanned_at, 1, 10), COUNT(*) FROM scan_events e \
             JOIN qrcodes q ON q.id = e.qrcode_id WHERE e.tenant_id = ",
        );
        qb.push_bind(ctx.tenant_id.0)
            .push(" AND q.tenant_id = ")
            .push_bind(ctx.tenant_id.0)
            .push(" AND substr(e.scanned_at, 1, 10) >= ")
            .push_bind(&start_s)
            .push(" AND substr(e.scanned_at, 1, 10) <= ")
            .push_bind(&today_s);
        push_visibility(&mut qb, ctx);
        qb.push(" GROUP BY 1");
        let scans: Vec<(String, i64)> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let mut days: Vec<DayCount> = (0..7)
            .map(|i| DayCount {
                day: start + Duration::days(i),
                dynamic_created: 0,
                static_created: 0,
                scans: 0,
            })
            .collect();
        let index: HashMap<String, usize> = days
            .iter()
            .enumerate()
            .map(|(i, d)| (d.day.to_string(), i))
            .collect();
        for (day, kind, n) in created {
            if let Some(&i) = index.get(&day) {
                if kind == "dynamic" {
                    days[i].dynamic_created = n as u64;
                } else {
                    days[i].static_created = n as u64;
                }
            }
        }
        for (day, n) in scans {
            if let Some(&i) = index.get(&day) {
                days[i].scans = n as u64;
            }
        }
        Ok(DashboardStats {
            total: dynamic + statik,
            dynamic,
            r#static: statik,
            total_scans: total_scans as u64,
            last_7_days: days,
        })
    }
}

#[async_trait]
impl ResolverRepository for SqliteBackend {
    async fn daily_salt(&self, day: NaiveDate, candidate: [u8; 32]) -> Result<[u8; 32]> {
        self.daily_salt_impl(day, candidate).await
    }

    async fn resolve(
        &self,
        host: Option<&str>,
        identifier: &Identifier,
    ) -> Result<Option<Resolved>> {
        // (domain id, tenant id), or (NULL, NULL) for the default namespace.
        let (domain, tenant) = match crate::domain::active_for_host(self, host).await? {
            Some((d, t)) => (Some(d), Some(t)),
            None => (None, None),
        };
        let row = sqlx::query(
            "SELECT q.id, q.tenant_id, d.target, d.state, \
                    t.status AS tenant_status, t.scan_notice, t.scan_notice_secs \
             FROM dynamic_qrcodes d \
             JOIN qrcodes q ON q.id = d.qrcode_id \
             JOIN tenants t ON t.id = q.tenant_id \
             WHERE d.identifier = ? AND d.domain_id IS ? AND (? IS NULL OR q.tenant_id = ?)",
        )
        .bind(&identifier.0)
        .bind(domain)
        .bind(tenant)
        .bind(tenant)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.map(|r| {
            let target: String = r.try_get("target").map_err(db_err)?;
            let state: String = r.try_get("state").map_err(db_err)?;
            Ok(Resolved {
                qrcode_id: QrcodeId(r.try_get("id").map_err(db_err)?),
                tenant_id: TenantId(r.try_get("tenant_id").map_err(db_err)?),
                target: Url::parse(&target)
                    .map_err(|e| Error::Storage(format!("bad stored url: {e}")))?,
                state: parse_state(&state)?,
                notice: crate::identity::scan_notice_from(
                    &r.try_get::<String, _>("scan_notice").map_err(db_err)?,
                    r.try_get("scan_notice_secs").map_err(db_err)?,
                )?,
                tenant_status: crate::identity::tenant_status_from(
                    &r.try_get::<String, _>("tenant_status").map_err(db_err)?,
                )?,
            })
        })
        .transpose()
    }

    async fn record_scan(
        &self,
        qrcode_id: QrcodeId,
        tenant_id: TenantId,
        at: DateTime<Utc>,
        meta: &ScanMeta,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let r = sqlx::query(
            "UPDATE dynamic_qrcodes SET scan_count = scan_count + 1 WHERE qrcode_id = ? AND tenant_id = ?",
        )
        .bind(qrcode_id.0)
        .bind(tenant_id.0)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        if r.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        sqlx::query(
            "INSERT INTO scan_events (qrcode_id, tenant_id, scanned_at, device, os, country, visitor) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(qrcode_id.0)
        .bind(tenant_id.0)
        .bind(ts(at))
        .bind(meta.device.map(crate::scan::device_str))
        .bind(meta.os.map(crate::scan::os_str))
        .bind(meta.country.as_ref().map(Country::as_str))
        .bind(meta.visitor.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }
}

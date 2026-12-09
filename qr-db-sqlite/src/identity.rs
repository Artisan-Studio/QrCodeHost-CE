//! Tenant, user, session and remember-token repositories.

use crate::{db_err, like_pattern, page_bounds, parse_ts, total_pages, ts, SqliteBackend};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use qr_core::*;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

fn role_str(r: Role) -> &'static str {
    match r {
        Role::Super => "super",
        Role::Admin => "admin",
        Role::Member => "member",
    }
}

fn parse_role(s: &str) -> Result<Role> {
    match s {
        "super" => Ok(Role::Super),
        "admin" => Ok(Role::Admin),
        "member" => Ok(Role::Member),
        o => Err(Error::Storage(format!("bad role {o:?}"))),
    }
}

const USER_COLS: &str =
    "id, tenant_id, username, email, password_hash, role, email_verified_at, created_at";

fn user_from_row(r: &SqliteRow) -> Result<User> {
    Ok(User {
        id: UserId(r.try_get("id").map_err(db_err)?),
        tenant_id: TenantId(r.try_get("tenant_id").map_err(db_err)?),
        username: r.try_get("username").map_err(db_err)?,
        email: r.try_get("email").map_err(db_err)?,
        password_hash: r.try_get("password_hash").map_err(db_err)?,
        role: parse_role(&r.try_get::<String, _>("role").map_err(db_err)?)?,
        email_verified_at: r
            .try_get::<Option<String>, _>("email_verified_at")
            .map_err(db_err)?
            .map(|s| parse_ts(&s))
            .transpose()?,
        created_at: parse_ts(&r.try_get::<String, _>("created_at").map_err(db_err)?)?,
    })
}

pub(crate) const TENANT_COLS: &str = "id, slug, status, scan_notice, scan_notice_secs, created_at";

pub(crate) fn tenant_status_from(s: &str) -> Result<TenantStatus> {
    match s {
        "active" => Ok(TenantStatus::Active),
        "suspended" => Ok(TenantStatus::Suspended),
        o => Err(Error::Storage(format!("bad tenant status {o:?}"))),
    }
}

pub(crate) fn scan_notice_from(kind: &str, secs: i64) -> Result<ScanNotice> {
    Ok(match kind {
        "none" => ScanNotice::None,
        "delay" => ScanNotice::Delay {
            seconds: secs.clamp(0, i64::from(u16::MAX)) as u16,
        }
        .normalized(),
        "click" => ScanNotice::ClickThrough,
        o => return Err(Error::Storage(format!("bad scan notice {o:?}"))),
    })
}

fn tenant_from_row(r: &SqliteRow) -> Result<Tenant> {
    let status: String = r.try_get("status").map_err(db_err)?;
    let notice: String = r.try_get("scan_notice").map_err(db_err)?;
    let secs: i64 = r.try_get("scan_notice_secs").map_err(db_err)?;
    Ok(Tenant {
        id: TenantId(r.try_get("id").map_err(db_err)?),
        slug: r.try_get("slug").map_err(db_err)?,
        status: tenant_status_from(&status)?,
        scan_notice: scan_notice_from(&notice, secs)?,
        created_at: parse_ts(&r.try_get::<String, _>("created_at").map_err(db_err)?)?,
    })
}

fn norm_email(e: &Option<String>) -> Result<Option<String>> {
    match e.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => Ok(Some(s.to_owned())),
    }
}

fn check_username(u: &str) -> Result<()> {
    if u.trim().is_empty() {
        return Err(Error::Invalid("username must not be empty".into()));
    }
    Ok(())
}

#[async_trait]
impl TenantRepository for SqliteBackend {
    async fn ensure_default(&self) -> Result<Tenant> {
        sqlx::query(
            "INSERT OR IGNORE INTO tenants (slug, status, created_at) VALUES ('default', 'active', ?)",
        )
        .bind(ts(Utc::now()))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        let row = sqlx::query(&format!(
            "SELECT {TENANT_COLS} FROM tenants WHERE slug = 'default'"
        ))
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        tenant_from_row(&row)
    }

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>> {
        let row = sqlx::query(&format!("SELECT {TENANT_COLS} FROM tenants WHERE id = ?"))
            .bind(id.0)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.as_ref().map(tenant_from_row).transpose()
    }

    async fn set_scan_notice(&self, id: TenantId, notice: ScanNotice) -> Result<()> {
        let (kind, secs) = match notice.normalized() {
            ScanNotice::None => ("none", 0),
            ScanNotice::Delay { seconds } => ("delay", i64::from(seconds)),
            ScanNotice::ClickThrough => ("click", 0),
        };
        let r =
            sqlx::query("UPDATE tenants SET scan_notice = ?, scan_notice_secs = ? WHERE id = ?")
                .bind(kind)
                .bind(secs)
                .bind(id.0)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        if r.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    async fn set_status(&self, id: TenantId, status: TenantStatus) -> Result<()> {
        let s = match status {
            TenantStatus::Active => "active",
            TenantStatus::Suspended => "suspended",
        };
        let r = sqlx::query("UPDATE tenants SET status = ? WHERE id = ?")
            .bind(s)
            .bind(id.0)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        if r.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

#[async_trait]
impl UserRepository for SqliteBackend {
    async fn find_by_login_identifier(&self, identifier: &str) -> Result<Option<User>> {
        let lc = identifier.trim().to_lowercase();
        if lc.is_empty() {
            return Ok(None);
        }
        let sql = format!(
            "SELECT {USER_COLS} FROM users WHERE username_lc = ?1 OR email_lc = ?1 ORDER BY id LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(lc)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.as_ref().map(user_from_row).transpose()
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<User>> {
        let lc = email.trim().to_lowercase();
        if lc.is_empty() {
            return Ok(None);
        }
        let sql = format!("SELECT {USER_COLS} FROM users WHERE email_lc = ?1 ORDER BY id LIMIT 1");
        let row = sqlx::query(&sql)
            .bind(lc)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.as_ref().map(user_from_row).transpose()
    }

    async fn set_email_verified(&self, id: UserId, at: DateTime<Utc>) -> Result<()> {
        let res = sqlx::query(
            "UPDATE users SET email_verified_at = COALESCE(email_verified_at, ?) WHERE id = ?",
        )
        .bind(ts(at))
        .bind(id.0)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    async fn get(&self, ctx: &TenantContext, id: UserId) -> Result<Option<User>> {
        let sql = format!("SELECT {USER_COLS} FROM users WHERE id = ? AND tenant_id = ?");
        let row = sqlx::query(&sql)
            .bind(id.0)
            .bind(ctx.tenant_id.0)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.as_ref().map(user_from_row).transpose()
    }

    async fn list(&self, ctx: &TenantContext, q: &UserListQuery) -> Result<Page<User>> {
        let (limit, offset, page, per_page) = page_bounds(q.page);
        let pat = q
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(like_pattern);

        fn filters<'a>(qb: &mut QueryBuilder<'a, Sqlite>, tenant: i64, pat: &'a Option<String>) {
            qb.push(" WHERE tenant_id = ").push_bind(tenant);
            if let Some(p) = pat {
                qb.push(" AND (username LIKE ")
                    .push_bind(p)
                    .push(" ESCAPE '\\' OR email LIKE ")
                    .push_bind(p)
                    .push(" ESCAPE '\\')");
            }
        }

        let mut cq = QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM users");
        filters(&mut cq, ctx.tenant_id.0, &pat);
        let total: i64 = cq
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        let col = match q.sort_by {
            UserSortBy::Id => "id",
            UserSortBy::Username => "username_lc",
        };
        let dir = match q.sort_dir {
            SortDir::Asc => "ASC",
            SortDir::Desc => "DESC",
        };
        let mut lq = QueryBuilder::<Sqlite>::new(format!("SELECT {USER_COLS} FROM users"));
        filters(&mut lq, ctx.tenant_id.0, &pat);
        lq.push(format!(" ORDER BY {col} {dir}, id ASC LIMIT "))
            .push_bind(limit)
            .push(" OFFSET ")
            .push_bind(offset);
        let rows = lq.build().fetch_all(&self.pool).await.map_err(db_err)?;
        let items = rows.iter().map(user_from_row).collect::<Result<Vec<_>>>()?;
        let total = total as u64;
        Ok(Page {
            items,
            total,
            page,
            total_pages: total_pages(total, per_page),
        })
    }

    async fn list_all(&self, ctx: &TenantContext) -> Result<Vec<User>> {
        let sql =
            format!("SELECT {USER_COLS} FROM users WHERE tenant_id = ? ORDER BY username_lc, id");
        let rows = sqlx::query(&sql)
            .bind(ctx.tenant_id.0)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        rows.iter().map(user_from_row).collect()
    }

    async fn create(&self, ctx: &TenantContext, new: NewUser) -> Result<User> {
        check_username(&new.username)?;
        let email = norm_email(&new.email)?;
        let now = Utc::now();
        let res = sqlx::query(
            "INSERT INTO users (tenant_id, username, username_lc, email, email_lc, password_hash, role, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(ctx.tenant_id.0)
        .bind(&new.username)
        .bind(new.username.trim().to_lowercase())
        .bind(&email)
        .bind(email.as_ref().map(|e| e.to_lowercase()))
        .bind(&new.password_hash)
        .bind(role_str(new.role))
        .bind(ts(now))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        UserRepository::get(self, ctx, UserId(res.last_insert_rowid()))
            .await?
            .ok_or(Error::NotFound)
    }

    async fn update(&self, ctx: &TenantContext, id: UserId, patch: UserPatch) -> Result<User> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        let sql = format!("SELECT {USER_COLS} FROM users WHERE id = ? AND tenant_id = ?");
        let row = sqlx::query(&sql)
            .bind(id.0)
            .bind(ctx.tenant_id.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
            .ok_or(Error::NotFound)?;
        let mut u = user_from_row(&row)?;
        if let Some(n) = patch.username {
            check_username(&n)?;
            u.username = n;
        }
        if let Some(e) = patch.email {
            let new = norm_email(&e)?;
            if new.as_ref().map(|e| e.to_lowercase()) != u.email.as_ref().map(|e| e.to_lowercase())
            {
                u.email_verified_at = None;
            }
            u.email = new;
        }
        if let Some(h) = patch.password_hash {
            u.password_hash = h;
        }
        if let Some(r) = patch.role {
            u.role = r;
        }
        sqlx::query(
            "UPDATE users SET username = ?, username_lc = ?, email = ?, email_lc = ?, password_hash = ?, role = ?, email_verified_at = ? \
             WHERE id = ? AND tenant_id = ?",
        )
        .bind(&u.username)
        .bind(u.username.trim().to_lowercase())
        .bind(&u.email)
        .bind(u.email.as_ref().map(|e| e.to_lowercase()))
        .bind(&u.password_hash)
        .bind(role_str(u.role))
        .bind(u.email_verified_at.map(ts))
        .bind(id.0)
        .bind(ctx.tenant_id.0)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(u)
    }

    async fn delete(&self, ctx: &TenantContext, id: UserId) -> Result<()> {
        let res = sqlx::query("DELETE FROM users WHERE id = ? AND tenant_id = ?")
            .bind(id.0)
            .bind(ctx.tenant_id.0)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        if res.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

#[async_trait]
impl AuthTokenRepository for SqliteBackend {
    async fn issue_token(&self, t: &NewAuthToken) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM auth_tokens WHERE user_id = ? AND purpose = ?")
            .bind(t.user_id.0)
            .bind(t.purpose.as_str())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        let res = sqlx::query(
            "INSERT INTO auth_tokens (user_id, purpose, token_hash, expires_at) VALUES (?, ?, ?, ?)",
        )
        .bind(t.user_id.0)
        .bind(t.purpose.as_str())
        .bind(&t.token_hash)
        .bind(ts(t.expires_at))
        .execute(&mut *tx)
        .await;
        match res {
            Ok(_) => {}
            Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
                return Err(Error::NotFound)
            }
            Err(e) => return Err(db_err(e)),
        }
        tx.commit().await.map_err(db_err)
    }

    async fn consume_token(
        &self,
        purpose: TokenPurpose,
        token_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<UserId>> {
        let row: Option<i64> = sqlx::query_scalar(
            "DELETE FROM auth_tokens WHERE token_hash = ? AND purpose = ? AND expires_at > ? RETURNING user_id",
        )
        .bind(token_hash)
        .bind(purpose.as_str())
        .bind(ts(now))
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(row.map(UserId))
    }

    async fn purge_expired_tokens(&self, now: DateTime<Utc>) -> Result<u64> {
        let res = sqlx::query("DELETE FROM auth_tokens WHERE expires_at <= ?")
            .bind(ts(now))
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(res.rows_affected())
    }
}

fn session_from_row(r: &SqliteRow) -> Result<Session> {
    let t = |c: &str| -> Result<DateTime<Utc>> {
        parse_ts(&r.try_get::<String, _>(c).map_err(db_err)?)
    };
    Ok(Session {
        id_hash: r.try_get("id_hash").map_err(db_err)?,
        user_id: UserId(r.try_get("user_id").map_err(db_err)?),
        tenant_id: TenantId(r.try_get("tenant_id").map_err(db_err)?),
        csrf_token: r.try_get("csrf_token").map_err(db_err)?,
        created_at: t("created_at")?,
        last_seen_at: t("last_seen_at")?,
        expires_at: t("expires_at")?,
    })
}

#[async_trait]
impl SessionRepository for SqliteBackend {
    async fn create(&self, s: &Session) -> Result<()> {
        sqlx::query(
            "INSERT INTO sessions (id_hash, user_id, tenant_id, csrf_token, created_at, last_seen_at, expires_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&s.id_hash)
        .bind(s.user_id.0)
        .bind(s.tenant_id.0)
        .bind(&s.csrf_token)
        .bind(ts(s.created_at))
        .bind(ts(s.last_seen_at))
        .bind(ts(s.expires_at))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    async fn get_by_hash(&self, id_hash: &str, now: DateTime<Utc>) -> Result<Option<Session>> {
        let row = sqlx::query(
            "SELECT id_hash, user_id, tenant_id, csrf_token, created_at, last_seen_at, expires_at \
             FROM sessions WHERE id_hash = ? AND expires_at > ?",
        )
        .bind(id_hash)
        .bind(ts(now))
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.as_ref().map(session_from_row).transpose()
    }

    async fn touch(&self, id_hash: &str, now: DateTime<Utc>) -> Result<()> {
        sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE id_hash = ?")
            .bind(ts(now))
            .bind(id_hash)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn delete(&self, id_hash: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id_hash = ?")
            .bind(id_hash)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn delete_all_for_user(&self, user_id: UserId) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(user_id.0)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn purge_expired(&self, now: DateTime<Utc>) -> Result<u64> {
        let r = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(ts(now))
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(r.rows_affected())
    }
}

#[async_trait]
impl RememberTokenRepository for SqliteBackend {
    async fn issue(&self, t: &RememberToken) -> Result<()> {
        sqlx::query(
            "INSERT INTO remember_tokens (series_id, tenant_id, user_id, token_hash, expires_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&t.series_id)
        .bind(t.tenant_id.0)
        .bind(t.user_id.0)
        .bind(&t.token_hash)
        .bind(ts(t.expires_at))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    /// Returns the row even if expired; the caller checks `expires_at`.
    async fn get_by_series(&self, series_id: &str) -> Result<Option<RememberToken>> {
        let row = sqlx::query(
            "SELECT series_id, tenant_id, user_id, token_hash, expires_at FROM remember_tokens WHERE series_id = ?",
        )
        .bind(series_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.map(|r| {
            Ok(RememberToken {
                series_id: r.try_get("series_id").map_err(db_err)?,
                tenant_id: TenantId(r.try_get("tenant_id").map_err(db_err)?),
                user_id: UserId(r.try_get("user_id").map_err(db_err)?),
                token_hash: r.try_get("token_hash").map_err(db_err)?,
                expires_at: parse_ts(&r.try_get::<String, _>("expires_at").map_err(db_err)?)?,
            })
        })
        .transpose()
    }

    async fn rotate(
        &self,
        series_id: &str,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        let r = sqlx::query(
            "UPDATE remember_tokens SET token_hash = ?, expires_at = ? WHERE series_id = ?",
        )
        .bind(token_hash)
        .bind(ts(expires_at))
        .bind(series_id)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if r.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    async fn revoke(&self, series_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM remember_tokens WHERE series_id = ?")
            .bind(series_id)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    async fn revoke_all_for_user(&self, user_id: UserId) -> Result<()> {
        sqlx::query("DELETE FROM remember_tokens WHERE user_id = ?")
            .bind(user_id.0)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }
}

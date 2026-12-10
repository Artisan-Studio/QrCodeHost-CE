//! In-memory (HashMap-backed) fakes of the qr-core repository traits, for
//! tests of qr-web and of module crates (`qr-web = { features = ["testing"] }`
//! as a dev-dependency). NOT for production: no persistence, coarse locking,
//! and the QR/resolver parts are inert.

use crate::config::Config;
use crate::state::AppState;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use qr_core::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Inner {
    users: HashMap<i64, User>,
    next_user: i64,
    sessions: HashMap<String, Session>,
    remember: HashMap<String, RememberToken>,
    suspended: bool,
    notice: ScanNotice,
    domains: Vec<Domain>,
    auth_tokens: Vec<(UserId, TokenPurpose, String, DateTime<Utc>)>,
}

/// One object implementing every fake repository trait.
#[derive(Default)]
pub struct FakeStore {
    inner: Mutex<Inner>,
}

pub const DEFAULT_TENANT: TenantId = TenantId(1);

impl FakeStore {
    pub fn new() -> Arc<FakeStore> {
        Arc::new(FakeStore::default())
    }

    /// Insert a user with an argon2id hash of `password` (cheap enough for tests).
    pub fn add_user(&self, username: &str, password: &str, role: Role) -> User {
        self.add_user_with_hash(
            username,
            &crate::password::hash_password(password).unwrap(),
            role,
        )
    }

    pub fn add_user_with_hash(&self, username: &str, hash: &str, role: Role) -> User {
        let mut g = self.inner.lock().unwrap();
        g.next_user += 1;
        let u = User {
            id: UserId(g.next_user),
            tenant_id: DEFAULT_TENANT,
            username: username.into(),
            email: Some(format!("{username}@example.test")),
            password_hash: hash.into(),
            role,
            email_verified_at: None,
            created_at: Utc::now(),
        };
        g.users.insert(u.id.0, u.clone());
        u
    }

    pub fn session_count(&self) -> usize {
        self.inner.lock().unwrap().sessions.len()
    }
    pub fn remember_count(&self) -> usize {
        self.inner.lock().unwrap().remember.len()
    }
    pub fn user_count(&self) -> usize {
        self.inner.lock().unwrap().users.len()
    }
    pub fn set_tenant_suspended(&self, v: bool) {
        self.inner.lock().unwrap().suspended = v;
    }
    /// Rewind every session's `last_seen_at` (idle-expiry tests).
    pub fn age_sessions(&self, by: chrono::Duration) {
        for s in self.inner.lock().unwrap().sessions.values_mut() {
            s.last_seen_at -= by;
        }
    }
    /// CSRF token of some stored session (single-session tests).
    pub fn first_session_csrf(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .sessions
            .values()
            .next()
            .map(|s| s.csrf_token.clone())
    }
    pub fn first_user_hash(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .users
            .values()
            .next()
            .map(|u| u.password_hash.clone())
    }
}

fn tenant(suspended: bool, notice: ScanNotice) -> Tenant {
    Tenant {
        scan_notice: notice,
        id: DEFAULT_TENANT,
        slug: "default".into(),
        status: if suspended {
            TenantStatus::Suspended
        } else {
            TenantStatus::Active
        },
        created_at: Utc::now(),
    }
}

#[async_trait]
impl TenantRepository for FakeStore {
    async fn ensure_default(&self) -> Result<Tenant> {
        let i = self.inner.lock().unwrap();
        Ok(tenant(i.suspended, i.notice))
    }
    async fn get(&self, id: TenantId) -> Result<Option<Tenant>> {
        let i = self.inner.lock().unwrap();
        Ok((id == DEFAULT_TENANT).then(|| tenant(i.suspended, i.notice)))
    }
    async fn set_scan_notice(&self, id: TenantId, notice: ScanNotice) -> Result<()> {
        if id != DEFAULT_TENANT {
            return Err(Error::NotFound);
        }
        self.inner.lock().unwrap().notice = notice.normalized();
        Ok(())
    }
    async fn set_status(&self, id: TenantId, status: TenantStatus) -> Result<()> {
        if id != DEFAULT_TENANT {
            return Err(Error::NotFound);
        }
        self.inner.lock().unwrap().suspended = status == TenantStatus::Suspended;
        Ok(())
    }
}

#[async_trait]
impl UserRepository for FakeStore {
    async fn find_by_login_identifier(&self, identifier: &str) -> Result<Option<User>> {
        let id = identifier.to_lowercase();
        Ok(self
            .inner
            .lock()
            .unwrap()
            .users
            .values()
            .find(|u| {
                u.username.to_lowercase() == id
                    || u.email
                        .as_ref()
                        .map(|e| e.to_lowercase() == id)
                        .unwrap_or(false)
            })
            .cloned())
    }
    async fn find_by_email(&self, email: &str) -> Result<Option<User>> {
        let e = email.trim().to_lowercase();
        Ok(self
            .inner
            .lock()
            .unwrap()
            .users
            .values()
            .find(|u| u.email.as_ref().is_some_and(|x| x.to_lowercase() == e))
            .cloned())
    }
    async fn set_email_verified(&self, id: UserId, at: DateTime<Utc>) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        let u = g.users.get_mut(&id.0).ok_or(Error::NotFound)?;
        u.email_verified_at.get_or_insert(at);
        Ok(())
    }
    async fn get(&self, ctx: &TenantContext, id: UserId) -> Result<Option<User>> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .users
            .get(&id.0)
            .filter(|u| u.tenant_id == ctx.tenant_id)
            .cloned())
    }
    async fn list(&self, ctx: &TenantContext, q: &UserListQuery) -> Result<Page<User>> {
        let mut all = self.list_all(ctx).await?;
        if let Some(s) = &q.search {
            all.retain(|u| u.username.contains(s.as_str()));
        }
        all.sort_by_key(|u| u.id);
        let total = all.len() as u64;
        let per = q.page.per_page.max(1) as usize;
        let total_pages = ((total as usize).div_ceil(per)).max(1) as u32;
        let start = (q.page.page.max(1) as usize - 1) * per;
        Ok(Page {
            items: all.into_iter().skip(start).take(per).collect(),
            total,
            page: q.page.page,
            total_pages,
        })
    }
    async fn list_all(&self, ctx: &TenantContext) -> Result<Vec<User>> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .users
            .values()
            .filter(|u| u.tenant_id == ctx.tenant_id)
            .cloned()
            .collect())
    }
    async fn create(&self, ctx: &TenantContext, new: NewUser) -> Result<User> {
        let mut g = self.inner.lock().unwrap();
        if g.users
            .values()
            .any(|u| u.username.eq_ignore_ascii_case(&new.username))
        {
            return Err(Error::Conflict("username taken".into()));
        }
        g.next_user += 1;
        let u = User {
            id: UserId(g.next_user),
            tenant_id: ctx.tenant_id,
            username: new.username,
            email: new.email,
            password_hash: new.password_hash,
            role: new.role,
            email_verified_at: None,
            created_at: Utc::now(),
        };
        g.users.insert(u.id.0, u.clone());
        Ok(u)
    }
    async fn update(&self, ctx: &TenantContext, id: UserId, p: UserPatch) -> Result<User> {
        let mut g = self.inner.lock().unwrap();
        let u = g
            .users
            .get_mut(&id.0)
            .filter(|u| u.tenant_id == ctx.tenant_id)
            .ok_or(Error::NotFound)?;
        if let Some(v) = p.username {
            u.username = v;
        }
        if let Some(v) = p.email {
            let same =
                v.as_ref().map(|e| e.to_lowercase()) == u.email.as_ref().map(|e| e.to_lowercase());
            if !same {
                u.email_verified_at = None;
            }
            u.email = v;
        }
        if let Some(v) = p.password_hash {
            u.password_hash = v;
        }
        if let Some(v) = p.role {
            u.role = v;
        }
        Ok(u.clone())
    }
    async fn delete(&self, ctx: &TenantContext, id: UserId) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        match g.users.get(&id.0) {
            Some(u) if u.tenant_id == ctx.tenant_id => {
                g.users.remove(&id.0);
                Ok(())
            }
            _ => Err(Error::NotFound),
        }
    }
}

#[async_trait]
impl AuthTokenRepository for FakeStore {
    async fn issue_token(&self, t: &NewAuthToken) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        if !g.users.contains_key(&t.user_id.0) {
            return Err(Error::NotFound);
        }
        g.auth_tokens
            .retain(|(u, p, _, _)| !(*u == t.user_id && *p == t.purpose));
        g.auth_tokens
            .push((t.user_id, t.purpose, t.token_hash.clone(), t.expires_at));
        Ok(())
    }
    async fn consume_token(
        &self,
        purpose: TokenPurpose,
        token_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<UserId>> {
        let mut g = self.inner.lock().unwrap();
        let pos = g
            .auth_tokens
            .iter()
            .position(|(_, p, h, exp)| *p == purpose && h == token_hash && *exp > now);
        Ok(pos.map(|i| g.auth_tokens.remove(i).0))
    }
    async fn purge_expired_tokens(&self, now: DateTime<Utc>) -> Result<u64> {
        let mut g = self.inner.lock().unwrap();
        let before = g.auth_tokens.len();
        g.auth_tokens.retain(|(_, _, _, exp)| *exp > now);
        Ok((before - g.auth_tokens.len()) as u64)
    }
}

#[async_trait]
impl SessionRepository for FakeStore {
    async fn create(&self, s: &Session) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .sessions
            .insert(s.id_hash.clone(), s.clone());
        Ok(())
    }
    async fn get_by_hash(&self, h: &str, now: DateTime<Utc>) -> Result<Option<Session>> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .sessions
            .get(h)
            .filter(|s| s.expires_at > now)
            .cloned())
    }
    async fn touch(&self, h: &str, now: DateTime<Utc>) -> Result<()> {
        if let Some(s) = self.inner.lock().unwrap().sessions.get_mut(h) {
            s.last_seen_at = now;
        }
        Ok(())
    }
    async fn delete(&self, h: &str) -> Result<()> {
        self.inner.lock().unwrap().sessions.remove(h);
        Ok(())
    }
    async fn delete_all_for_user(&self, u: UserId) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .sessions
            .retain(|_, s| s.user_id != u);
        Ok(())
    }
    async fn purge_expired(&self, now: DateTime<Utc>) -> Result<u64> {
        let mut g = self.inner.lock().unwrap();
        let before = g.sessions.len();
        g.sessions.retain(|_, s| s.expires_at > now);
        Ok((before - g.sessions.len()) as u64)
    }
}

#[async_trait]
impl RememberTokenRepository for FakeStore {
    async fn issue(&self, t: &RememberToken) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .remember
            .insert(t.series_id.clone(), t.clone());
        Ok(())
    }
    async fn get_by_series(&self, s: &str) -> Result<Option<RememberToken>> {
        Ok(self.inner.lock().unwrap().remember.get(s).cloned())
    }
    async fn rotate(&self, s: &str, hash: &str, exp: DateTime<Utc>) -> Result<()> {
        match self.inner.lock().unwrap().remember.get_mut(s) {
            Some(t) => {
                t.token_hash = hash.into();
                t.expires_at = exp;
                Ok(())
            }
            None => Err(Error::NotFound),
        }
    }
    async fn revoke(&self, s: &str) -> Result<()> {
        self.inner.lock().unwrap().remember.remove(s);
        Ok(())
    }
    async fn revoke_all_for_user(&self, u: UserId) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .remember
            .retain(|_, t| t.user_id != u);
        Ok(())
    }
}

/// Inert: every call fails with `Storage("not implemented in FakeStore")`
/// except `list`/`stats`, which are empty.
#[async_trait]
impl QrcodeRepository for FakeStore {
    async fn create(&self, _: &TenantContext, _: NewQrcode) -> Result<Qrcode> {
        Err(Error::Storage("not implemented in FakeStore".into()))
    }
    async fn get(&self, _: &TenantContext, _: QrcodeId) -> Result<Option<Qrcode>> {
        Ok(None)
    }
    async fn list(&self, _: &TenantContext, q: &QrListQuery) -> Result<Page<Qrcode>> {
        Ok(Page {
            items: vec![],
            total: 0,
            page: q.page.page,
            total_pages: 1,
        })
    }
    async fn update(&self, _: &TenantContext, _: QrcodeId, _: QrcodePatch) -> Result<Qrcode> {
        Err(Error::NotFound)
    }
    async fn delete(&self, _: &TenantContext, _: QrcodeId) -> Result<()> {
        Err(Error::NotFound)
    }
    async fn recent_scans(&self, _: &TenantContext, _: QrcodeId, _: u32) -> Result<Vec<ScanEvent>> {
        Err(Error::NotFound)
    }
    async fn stats(&self, _: &TenantContext, today: chrono::NaiveDate) -> Result<DashboardStats> {
        let days = (0..7)
            .rev()
            .map(|i| DayCount {
                day: today - chrono::Duration::days(i),
                dynamic_created: 0,
                static_created: 0,
                scans: 0,
            })
            .collect();
        Ok(DashboardStats {
            total: 0,
            dynamic: 0,
            r#static: 0,
            total_scans: 0,
            last_7_days: days,
        })
    }
}

#[async_trait]
impl ResolverRepository for FakeStore {
    async fn resolve(&self, _: Option<&str>, _: &Identifier) -> Result<Option<Resolved>> {
        Ok(None)
    }
    async fn record_scan(
        &self,
        _: QrcodeId,
        _: TenantId,
        _: DateTime<Utc>,
        _: &ScanMeta,
    ) -> Result<()> {
        Ok(())
    }
    async fn daily_salt(&self, _: chrono::NaiveDate, candidate: [u8; 32]) -> Result<[u8; 32]> {
        Ok(candidate)
    }
}

#[async_trait]
impl DomainRepository for FakeStore {
    async fn create(&self, ctx: &TenantContext, new: NewDomain) -> Result<Domain> {
        let fqdn = normalize_fqdn(&new.fqdn).ok_or_else(|| Error::Invalid("fqdn".into()))?;
        let mut g = self.inner.lock().unwrap();
        if g.domains
            .iter()
            .any(|d| d.fqdn == fqdn && d.status != DomainStatus::Removed)
        {
            return Err(Error::Conflict("domain already registered".into()));
        }
        let d = Domain {
            id: DomainId(g.domains.len() as i64 + 1),
            tenant_id: ctx.tenant_id,
            owner_user_id: new.owner_user_id,
            fqdn,
            kind: new.kind,
            status: DomainStatus::Pending,
            verification_txt: new.verification_txt,
            verified_at: None,
            created_at: Utc::now(),
        };
        g.domains.push(d.clone());
        Ok(d)
    }
    async fn get(&self, ctx: &TenantContext, id: DomainId) -> Result<Option<Domain>> {
        let g = self.inner.lock().unwrap();
        Ok(g.domains
            .iter()
            .find(|d| d.id == id && d.tenant_id == ctx.tenant_id)
            .cloned())
    }
    async fn list(&self, ctx: &TenantContext) -> Result<Vec<Domain>> {
        let g = self.inner.lock().unwrap();
        let mut v: Vec<_> = g
            .domains
            .iter()
            .filter(|d| d.tenant_id == ctx.tenant_id)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.fqdn.cmp(&b.fqdn));
        Ok(v)
    }
    async fn find_active_by_fqdn(&self, fqdn: &str) -> Result<Option<Domain>> {
        let Some(fqdn) = normalize_fqdn(fqdn) else {
            return Ok(None);
        };
        let g = self.inner.lock().unwrap();
        Ok(g.domains
            .iter()
            .find(|d| d.fqdn == fqdn && d.status == DomainStatus::Active)
            .cloned())
    }
    async fn set_domain_status(
        &self,
        id: DomainId,
        status: DomainStatus,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        let d = g
            .domains
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or(Error::NotFound)?;
        d.status = status;
        if status == DomainStatus::Active && d.verified_at.is_none() {
            d.verified_at = Some(at);
        }
        Ok(())
    }
}

pub struct NullRenderer;
impl QrRenderer for NullRenderer {
    fn render(&self, payload: &str, _: &RenderOptions) -> Result<ImageBytes> {
        Ok(payload.as_bytes().to_vec())
    }
}

/// Records every message instead of sending it.
#[derive(Default)]
pub struct RecordingMailer {
    pub sent: Mutex<Vec<Email>>,
}
#[async_trait]
impl Mailer for RecordingMailer {
    async fn send(&self, email: &Email) -> Result<()> {
        self.sent.lock().unwrap().push(email.clone());
        Ok(())
    }
}

pub struct NullArtifacts;
#[async_trait]
impl ArtifactStorage for NullArtifacts {
    async fn get_cached(&self, _: &TenantContext, _: &ArtifactKey) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    async fn put_cached(&self, _: &TenantContext, _: &ArtifactKey, _: &[u8]) -> Result<()> {
        Ok(())
    }
    async fn delete_cached(&self, _: &TenantContext, _: &ArtifactKey) -> Result<()> {
        Ok(())
    }
}

/// A fully wired `AppState` over a fresh `FakeStore`.
pub fn app_state(config: Config) -> (AppState, Arc<FakeStore>) {
    let s = FakeStore::new();
    let state = AppState {
        tenants: s.clone(),
        users: s.clone(),
        sessions: s.clone(),
        remember: s.clone(),
        tokens: s.clone(),
        qrcodes: s.clone(),
        resolver: s.clone(),
        domains: s.clone(),
        renderer: Arc::new(NullRenderer),
        artifacts: Arc::new(NullArtifacts),
        config: Arc::new(config),
        entitlements: Arc::new(AllowAll),
        mailer: None,
        geo: None,
        ext: Default::default(),
    };
    (state, s)
}

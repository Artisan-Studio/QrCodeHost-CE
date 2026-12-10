//! Repository traits. ZERO SQL here. Every method takes `&TenantContext`
//! EXCEPT the three deliberate pre-tenant operations, each named and
//! documented: `UserRepository::find_by_login_identifier`,
//! `SessionRepository::get_by_hash`, `ResolverRepository::*`,
//! `DomainRepository::find_active_by_fqdn`.

use crate::ids::*;
use crate::model::*;
use crate::scan::{ScanEvent, ScanMeta};
use crate::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy)]
pub struct Pagination {
    pub page: u32, // 1-based
    pub per_page: u32,
}

impl Default for Pagination {
    fn default() -> Self {
        Pagination {
            page: 1,
            per_page: 15,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: u32,
    pub total_pages: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

/// Allow-listed sort columns. The web layer parses user input into this
/// enum, so a sort parameter can never reach SQL as free text (the PHP
/// order_by injection finding).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrSortBy {
    Id,
    Label,
    CreatedAt,
    UpdatedAt,
    ScanCount,
    /// PHP `id_owner` ordering (by owner id; shared/NULL first when ascending).
    Owner,
    /// Dynamic only: the redirect identifier.
    Identifier,
    /// Dynamic only: the target URL.
    Target,
    /// Static only: the content type (text, wifi, ...).
    ContentType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindFilter {
    Dynamic,
    Static,
}

#[derive(Debug, Clone)]
pub struct QrListQuery {
    pub kind: KindFilter,
    pub search: Option<String>,
    pub sort_by: QrSortBy,
    pub sort_dir: SortDir,
    pub page: Pagination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserSortBy {
    Id,
    Username,
}

#[derive(Debug, Clone)]
pub struct UserListQuery {
    pub search: Option<String>,
    pub sort_by: UserSortBy,
    pub sort_dir: SortDir,
    pub page: Pagination,
}

#[derive(Debug, Clone)]
pub struct NewUser {
    pub username: String,
    pub email: Option<String>,
    pub password_hash: String,
    pub role: Role,
}

#[derive(Debug, Clone, Default)]
pub struct UserPatch {
    pub username: Option<String>,
    /// Some(None) clears the email.
    pub email: Option<Option<String>>,
    pub password_hash: Option<String>,
    pub role: Option<Role>,
}

/// One day of dashboard counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayCount {
    pub day: chrono::NaiveDate,
    pub dynamic_created: u64,
    pub static_created: u64,
    pub scans: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardStats {
    pub total: u64,
    pub dynamic: u64,
    pub r#static: u64,
    pub total_scans: u64,
    /// Oldest first, exactly 7 entries ending today (UTC).
    pub last_7_days: Vec<DayCount>,
}

#[async_trait]
pub trait TenantRepository: Send + Sync {
    /// CE: creates (first run) or returns the single seeded tenant.
    async fn ensure_default(&self) -> Result<Tenant>;
    async fn get(&self, id: TenantId) -> Result<Option<Tenant>>;
    /// PLATFORM-LEVEL (no TenantContext): set by the hosted billing job.
    /// `NotFound` for an unknown tenant. Stored normalized.
    async fn set_scan_notice(&self, id: TenantId, notice: ScanNotice) -> Result<()>;
    /// PLATFORM-LEVEL: suspend (abuse) or reactivate. A suspended tenant
    /// cannot log in and its codes stop resolving. `NotFound` if unknown.
    async fn set_status(&self, id: TenantId, status: TenantStatus) -> Result<()>;
}

#[async_trait]
pub trait UserRepository: Send + Sync {
    /// PRE-TENANT. Login resolves the user before a tenant is known.
    /// Matches username OR email (case-insensitive). Unique per edition
    /// rules in docs/architecture/tenancy-and-auth.md.
    async fn find_by_login_identifier(&self, identifier: &str) -> Result<Option<User>>;
    /// PRE-TENANT. The user whose `email` equals `email` (trimmed,
    /// case-insensitive); used by password reset, which starts from an
    /// address. Never matches a username.
    async fn find_by_email(&self, email: &str) -> Result<Option<User>>;
    /// PLATFORM-LEVEL (the user just proved they hold the address by using an
    /// emailed token). Stamps `email_verified_at = at` unless already set, so
    /// the first confirmation time is kept. `NotFound` for an unknown user.
    async fn set_email_verified(&self, id: UserId, at: DateTime<Utc>) -> Result<()>;
    async fn get(&self, ctx: &TenantContext, id: UserId) -> Result<Option<User>>;
    async fn list(&self, ctx: &TenantContext, q: &UserListQuery) -> Result<Page<User>>;
    /// All users in the tenant, for owner pickers.
    async fn list_all(&self, ctx: &TenantContext) -> Result<Vec<User>>;
    /// Conflict if username/email already taken (per edition scope).
    async fn create(&self, ctx: &TenantContext, new: NewUser) -> Result<User>;
    /// Changing the email to a different address (case-insensitively), or
    /// clearing it, also clears `email_verified_at`.
    async fn update(&self, ctx: &TenantContext, id: UserId, patch: UserPatch) -> Result<User>;
    async fn delete(&self, ctx: &TenantContext, id: UserId) -> Result<()>;
}

#[async_trait]
pub trait AuthTokenRepository: Send + Sync {
    /// Stores `t`, first removing the user's other tokens for the same
    /// purpose, so only the newest emailed link works. `NotFound` for an
    /// unknown user.
    async fn issue_token(&self, t: &NewAuthToken) -> Result<()>;
    /// PRE-TENANT. Atomically uses up the token: returns its user iff
    /// `token_hash` is stored for `purpose` and unexpired at `now`, and
    /// removes it, so a link works once even under concurrent clicks. Unknown,
    /// expired, wrong-purpose or already-used tokens give `None`.
    async fn consume_token(
        &self,
        purpose: TokenPurpose,
        token_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<UserId>>;
    /// Deletes expired tokens; returns how many.
    async fn purge_expired_tokens(&self, now: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait SessionRepository: Send + Sync {
    async fn create(&self, session: &Session) -> Result<()>;
    /// PRE-TENANT. The session is what establishes the tenant context.
    /// Returns None if missing or expired.
    async fn get_by_hash(&self, id_hash: &str, now: DateTime<Utc>) -> Result<Option<Session>>;
    async fn touch(&self, id_hash: &str, now: DateTime<Utc>) -> Result<()>;
    async fn delete(&self, id_hash: &str) -> Result<()>;
    async fn delete_all_for_user(&self, user_id: UserId) -> Result<()>;
    async fn purge_expired(&self, now: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait RememberTokenRepository: Send + Sync {
    async fn issue(&self, token: &RememberToken) -> Result<()>;
    async fn get_by_series(&self, series_id: &str) -> Result<Option<RememberToken>>;
    /// Replace the token hash + expiry for a series (rotation on use).
    async fn rotate(
        &self,
        series_id: &str,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<()>;
    async fn revoke(&self, series_id: &str) -> Result<()>;
    async fn revoke_all_for_user(&self, user_id: UserId) -> Result<()>;
}

#[async_trait]
pub trait QrcodeRepository: Send + Sync {
    async fn create(&self, ctx: &TenantContext, new: NewQrcode) -> Result<Qrcode>;
    async fn get(&self, ctx: &TenantContext, id: QrcodeId) -> Result<Option<Qrcode>>;
    /// Non-super users see their own + unowned codes (PHP semantics);
    /// Super sees everything in the tenant.
    async fn list(&self, ctx: &TenantContext, q: &QrListQuery) -> Result<Page<Qrcode>>;
    async fn update(&self, ctx: &TenantContext, id: QrcodeId, patch: QrcodePatch)
        -> Result<Qrcode>;
    async fn delete(&self, ctx: &TenantContext, id: QrcodeId) -> Result<()>;
    async fn stats(&self, ctx: &TenantContext, today: chrono::NaiveDate) -> Result<DashboardStats>;
    /// Newest first, at most `limit`. `NotFound` unless `get` would return
    /// the code.
    async fn recent_scans(
        &self,
        ctx: &TenantContext,
        id: QrcodeId,
        limit: u32,
    ) -> Result<Vec<ScanEvent>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub qrcode_id: QrcodeId,
    pub tenant_id: TenantId,
    pub target: url::Url,
    pub state: QrState,
    /// The owning tenant's notice level (see [`ScanNotice`]).
    pub notice: ScanNotice,
    /// The owning tenant's status; suspended tenants' codes do not resolve.
    pub tenant_status: TenantStatus,
}

#[async_trait]
pub trait DomainRepository: Send + Sync {
    /// `Invalid` for a bad fqdn or an owner outside the tenant; `Forbidden`
    /// if a Member names another owner; `Conflict` if any tenant holds the
    /// fqdn in a status other than `Removed`. Starts `Pending`.
    async fn create(&self, ctx: &TenantContext, new: NewDomain) -> Result<Domain>;
    async fn get(&self, ctx: &TenantContext, id: DomainId) -> Result<Option<Domain>>;
    /// Every domain of the tenant, `Removed` included, by fqdn.
    async fn list(&self, ctx: &TenantContext) -> Result<Vec<Domain>>;
    /// PLATFORM-LEVEL, PRE-TENANT: the `Active` domain whose fqdn is `fqdn`
    /// (normalized like [`normalize_fqdn`], so case and a trailing dot do not
    /// matter), whatever tenant holds it. `None` for any other status, an
    /// unknown name or an invalid one. Lets an edition decide, before any
    /// tenant is known, whether a request's host is one of its own custom
    /// hosts (CE has none, so never calls it).
    async fn find_active_by_fqdn(&self, fqdn: &str) -> Result<Option<Domain>>;
    /// PLATFORM-LEVEL: the verification job. Becoming `Active` stamps
    /// `verified_at = at` the first time. `NotFound` if unknown.
    async fn set_domain_status(
        &self,
        id: DomainId,
        status: DomainStatus,
        at: DateTime<Utc>,
    ) -> Result<()>;
}

#[async_trait]
pub trait ResolverRepository: Send + Sync {
    /// PUBLIC, PRE-TENANT. A `host` naming an `Active` domain resolves only
    /// codes parked on that domain (and of that domain's tenant). Any other
    /// host, or none, resolves instance-default codes (`domain_id` None):
    /// CE has no domains, so CE resolves every host the same way. The host
    /// is normalized like [`normalize_fqdn`] (callers strip the port).
    async fn resolve(
        &self,
        host: Option<&str>,
        identifier: &Identifier,
    ) -> Result<Option<Resolved>>;
    /// Appends a scan_events row AND bumps the denormalized counter.
    async fn record_scan(
        &self,
        qrcode_id: QrcodeId,
        tenant_id: TenantId,
        at: DateTime<Utc>,
        meta: &ScanMeta,
    ) -> Result<()>;
    /// PLATFORM-LEVEL. The visitor-hash salt for `day`, shared by every
    /// node: stores `candidate` if `day` has none yet, and returns whichever
    /// is stored. Deletes salts older than the day before `day`, so old
    /// visitor hashes become unlinkable.
    async fn daily_salt(&self, day: chrono::NaiveDate, candidate: [u8; 32]) -> Result<[u8; 32]>;
}

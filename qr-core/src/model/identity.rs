use crate::ids::{TenantId, UserId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TenantStatus {
    Active,
    Suspended,
}

/// What a scan of a tenant's dynamic codes shows before it redirects.
///
/// A neutral core concept: the resolver renders it and never knows why it
/// is set. The hosted billing job walks unpaid accounts down the "lapse
/// ladder" (docs/business/how-not-to-be-evil.md); CE never sets it, so CE
/// always redirects straight away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScanNotice {
    /// Redirect immediately.
    #[default]
    None,
    /// Show the notice, then redirect after this many seconds.
    Delay { seconds: u16 },
    /// Show the notice with a continue button; no automatic redirect.
    ClickThrough,
}

impl ScanNotice {
    /// Upper bound for `Delay`, so a bad value can never strand a scanner.
    pub const MAX_DELAY_SECS: u16 = 120;

    /// Clamp `Delay` into `1..=MAX_DELAY_SECS`; `Delay { 0 }` means `None`.
    pub fn normalized(self) -> Self {
        match self {
            ScanNotice::Delay { seconds: 0 } => ScanNotice::None,
            ScanNotice::Delay { seconds } => ScanNotice::Delay {
                seconds: seconds.min(Self::MAX_DELAY_SECS),
            },
            other => other,
        }
    }
}

/// Isolation boundary. CE: exactly one, seeded at install. Hosted V1:
/// one per customer account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tenant {
    pub id: TenantId,
    pub slug: String,
    pub status: TenantStatus,
    pub scan_notice: ScanNotice,
    pub created_at: DateTime<Utc>,
}

/// Within-tenant role. CE uses all three; hosted V1's single user is
/// always Super of their own tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Super,
    Admin,
    Member,
}

impl Role {
    /// Privilege rank: Member 0 < Admin 1 < Super 2.
    pub const fn rank(self) -> u8 {
        match self {
            Role::Member => 0,
            Role::Admin => 1,
            Role::Super => 2,
        }
    }

    /// Does this role carry at least the privileges of `required`?
    pub const fn at_least(self, required: Role) -> bool {
        self.rank() >= required.rank()
    }

    /// Parse the PHP app's stored role strings for data migration.
    pub fn from_legacy(s: &str) -> Option<Role> {
        match s {
            "super" => Some(Role::Super),
            "admin" => Some(Role::Admin),
            "user" => Some(Role::Member),
            _ => None,
        }
    }
}

/// Authenticated principal. Belongs to exactly one tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub tenant_id: TenantId,
    pub username: String,
    pub email: Option<String>,
    pub password_hash: String,
    pub role: Role,
    /// When the address in `email` was confirmed through an emailed link.
    /// `None` = never confirmed, or the address changed since. CE does not
    /// require it; hosted gates paid features on it.
    pub email_verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Request-scoped context, built once after the session loads and passed
/// into every repository call. In CE the tenant is always the seeded
/// default; in hosted it scopes every query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TenantContext {
    pub tenant_id: TenantId,
    pub actor: UserId,
    pub role: Role,
}

impl TenantContext {
    pub fn is_super(&self) -> bool {
        matches!(self.role, Role::Super)
    }

    pub fn can_manage_users(&self) -> bool {
        matches!(self.role, Role::Super)
    }
}

/// Server-side session, shared via the DB so any instance behind the
/// load balancer can serve any request. The cookie carries an opaque
/// token whose hash is stored here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id_hash: String,
    pub user_id: UserId,
    pub tenant_id: TenantId,
    pub csrf_token: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Remember-me token. CSPRNG, hashed at rest, shared via the DB. A
/// separate table from `Session` (different lifetime and rotation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberToken {
    pub series_id: String,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
}

impl PartialOrd for Role {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Ordered by privilege: `Member < Admin < Super`.
impl Ord for Role {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

#[cfg(test)]
mod role_tests {
    use super::Role;

    #[test]
    fn roles_order_by_privilege() {
        assert!(Role::Member < Role::Admin && Role::Admin < Role::Super);
        assert!(Role::Super.at_least(Role::Admin) && Role::Admin.at_least(Role::Admin));
        assert!(!Role::Member.at_least(Role::Admin));
        assert_eq!(Role::Super.max(Role::Member), Role::Super);
    }
}

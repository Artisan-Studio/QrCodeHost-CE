use crate::ids::{TenantId, UserId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TenantStatus {
    Active,
    Suspended,
}

/// Isolation boundary. CE: exactly one, seeded at install. Hosted V1:
/// one per customer account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tenant {
    pub id: TenantId,
    pub slug: String,
    pub status: TenantStatus,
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
    pub user_id: UserId,
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
}

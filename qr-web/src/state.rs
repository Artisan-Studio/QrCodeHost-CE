use crate::config::Config;
use qr_core::*;
use std::sync::Arc;

/// Shared, cheaply clonable application state. Repositories are trait
/// objects so the same `build()` serves the SQLite and Postgres editions.
#[derive(Clone)]
pub struct AppState {
    pub tenants: Arc<dyn TenantRepository>,
    pub users: Arc<dyn UserRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub remember: Arc<dyn RememberTokenRepository>,
    /// Emailed-link tokens (verify address, reset password).
    pub tokens: Arc<dyn AuthTokenRepository>,
    pub qrcodes: Arc<dyn QrcodeRepository>,
    pub resolver: Arc<dyn ResolverRepository>,
    pub domains: Arc<dyn DomainRepository>,
    pub renderer: Arc<dyn QrRenderer>,
    pub artifacts: Arc<dyn ArtifactStorage>,
    /// What each account may do (CE: `AllowAll`).
    pub entitlements: Arc<dyn EntitlementsProvider>,
    /// Outgoing email, if configured. CE: `None` (email features off).
    pub mailer: Option<Arc<dyn Mailer>>,
    /// IP -> country for scan events. CE: `None`.
    pub geo: Option<Arc<dyn GeoLookup>>,
    pub config: Arc<Config>,
    /// Services registered by the binary for modules that need more than
    /// the core provides (see [`crate::extensions`]).
    pub ext: crate::extensions::Extensions,
}

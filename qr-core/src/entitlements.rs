//! What an account may do. A core seam: the qrcodes module (and later
//! domains and analytics) ask it; CE answers "everything" via [`AllowAll`];
//! the hosted edition answers from subscription state. Core never learns
//! about plans, prices or billing.
//!
//! The resolver never consults this. A printed code's behaviour is governed
//! only by [`crate::ScanNotice`] and tenant suspension.

use crate::ids::TenantId;
use crate::Result;
use async_trait::async_trait;

/// How much scan analytics an account sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnalyticsLevel {
    /// Totals and per-day counts.
    Basic,
    /// Everything: devices, countries, unique visitors.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entitlements {
    /// May create and edit dynamic codes.
    pub dynamic_codes: bool,
    /// Most dynamic codes the account may have; `None` = no limit. Checked
    /// when creating one; existing codes over a lowered limit keep working
    /// and stay editable.
    pub max_dynamic_codes: Option<u32>,
    /// May attach custom domains.
    pub custom_domains: bool,
    pub analytics: AnalyticsLevel,
    /// Lapsed account: list, view, download and delete still work; creating
    /// and editing codes do not.
    pub read_only: bool,
}

impl Entitlements {
    /// Everything allowed (CE).
    pub const ALL: Entitlements = Entitlements {
        dynamic_codes: true,
        max_dynamic_codes: None,
        custom_domains: true,
        analytics: AnalyticsLevel::Full,
        read_only: false,
    };
}

#[async_trait]
pub trait EntitlementsProvider: Send + Sync {
    async fn for_tenant(&self, tenant: TenantId) -> Result<Entitlements>;
}

/// CE: every account may do everything.
pub struct AllowAll;

#[async_trait]
impl EntitlementsProvider for AllowAll {
    async fn for_tenant(&self, _: TenantId) -> Result<Entitlements> {
        Ok(Entitlements::ALL)
    }
}

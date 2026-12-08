use crate::ids::{DomainId, QrcodeId, TenantId, UserId};
use crate::model::StaticContent;
use crate::render::RenderOptions;
use chrono::{DateTime, Utc};
use rand::{rngs::OsRng, Rng};
use serde::{Deserialize, Serialize};
use url::Url;

/// Public short identifier of a dynamic QR code (appears in the resolver
/// URL). CSPRNG base62, 10 chars (~59 bits) — replaces the PHP `rand(5,8)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identifier(pub String);

impl Identifier {
    pub const LEN: usize = 10;
    const ALPHABET: &'static [u8] =
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

    pub fn generate() -> Identifier {
        let mut rng = OsRng;
        let s: String = (0..Self::LEN)
            .map(|_| Self::ALPHABET[rng.gen_range(0..Self::ALPHABET.len())] as char)
            .collect();
        Identifier(s)
    }

    /// Accepts only the characters we generate, so a hostile path segment
    /// can never reach a query as anything but a plain token.
    pub fn parse(s: &str) -> Option<Identifier> {
        let ok = !s.is_empty()
            && s.len() <= 32
            && s.bytes().all(|b| Self::ALPHABET.contains(&b));
        ok.then(|| Identifier(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QrState {
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dynamic {
    pub identifier: Identifier,
    /// Which parked domain resolves it; None = instance/platform default.
    pub domain_id: Option<DomainId>,
    pub target: Url,
    pub state: QrState,
    /// Denormalized convenience counter; truth is the scan_events log.
    pub scan_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QrKind {
    Dynamic(Dynamic),
    Static(StaticContent),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Qrcode {
    pub id: QrcodeId,
    pub tenant_id: TenantId,
    /// None = shared across the tenant's users.
    pub owner_user_id: Option<UserId>,
    /// Human name only. NEVER used as a filesystem path.
    pub label: String,
    pub render: RenderOptions,
    pub kind: QrKind,
    pub created_by: UserId,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Qrcode {
    /// The exact string encoded in the image. Dynamic codes encode the
    /// resolver URL, so editing the target never changes the image.
    pub fn payload(&self, resolver_base: &str) -> String {
        match &self.kind {
            QrKind::Dynamic(d) => {
                format!("{}/{}", resolver_base.trim_end_matches('/'), d.identifier.0)
            }
            QrKind::Static(c) => c.payload(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewQrcode {
    pub owner_user_id: Option<UserId>,
    pub label: String,
    pub render: RenderOptions,
    /// For Dynamic the caller supplies `Identifier::generate()`; the repo
    /// retries with a fresh one on the rare unique-index conflict by
    /// returning `Error::Conflict` so the caller can regenerate.
    pub kind: QrKind,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QrcodePatch {
    pub label: Option<String>,
    /// Some(None) = clear owner (shared); Some(Some(u)) = assign.
    pub owner_user_id: Option<Option<UserId>>,
    pub render: Option<RenderOptions>,
    /// Dynamic only.
    pub target: Option<Url>,
    pub state: Option<QrState>,
    /// Static only.
    pub static_content: Option<StaticContent>,
}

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

    /// Paths a custom domain answers itself (health check, crawler and
    /// browser probes), so they can never be a code's identifier. None of
    /// them can be built from [`Self::ALPHABET`] (they contain `_` or `.`),
    /// and [`Identifier::parse`] additionally refuses them by name, so the
    /// guarantee survives a future change of alphabet.
    pub const RESERVED: &'static [&'static str] = &["__check", "robots.txt", "favicon.ico"];

    pub fn is_reserved(s: &str) -> bool {
        Self::RESERVED.iter().any(|r| r.eq_ignore_ascii_case(s))
    }

    pub fn generate() -> Identifier {
        let mut rng = OsRng;
        loop {
            let s: String = (0..Self::LEN)
                .map(|_| Self::ALPHABET[rng.gen_range(0..Self::ALPHABET.len())] as char)
                .collect();
            if !Self::is_reserved(&s) {
                return Identifier(s);
            }
        }
    }

    /// Accepts only the characters we generate, so a hostile path segment
    /// can never reach a query as anything but a plain token.
    pub fn parse(s: &str) -> Option<Identifier> {
        let ok = !s.is_empty()
            && s.len() <= 32
            && s.bytes().all(|b| Self::ALPHABET.contains(&b))
            && !Self::is_reserved(s);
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
    /// `resolver_base` is the platform's `{BASE_URL}/r`; a code parked on a
    /// domain is addressed by [`Qrcode::payload_on`] instead.
    pub fn payload(&self, resolver_base: &str) -> String {
        self.payload_on(resolver_base, None)
    }

    /// Like [`Qrcode::payload`], for a code whose domain has been looked up:
    /// `domain_fqdn` is the fqdn of `domain_id` (`Some` iff the code has
    /// one). A code on a domain is served at the root of its host,
    /// `https://{fqdn}/{identifier}` (no `/r/`), and `resolver_base` is not
    /// used for it. The caller-side helper in the qrcodes module is the one
    /// place that does the lookup.
    pub fn payload_on(&self, resolver_base: &str, domain_fqdn: Option<&str>) -> String {
        match &self.kind {
            QrKind::Dynamic(d) => match domain_fqdn {
                Some(fqdn) => format!("https://{fqdn}/{}", d.identifier.0),
                None => format!("{}/{}", resolver_base.trim_end_matches('/'), d.identifier.0),
            },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_paths_are_never_identifiers() {
        for r in Identifier::RESERVED {
            assert!(Identifier::is_reserved(r));
            assert_eq!(Identifier::parse(r), None, "{r}");
            assert_eq!(Identifier::parse(&r.to_uppercase()), None, "{r}");
        }
        // Generated identifiers (many, to cover the alphabet) are never reserved.
        for _ in 0..2000 {
            let g = Identifier::generate();
            assert!(!Identifier::is_reserved(&g.0));
            assert!(Identifier::parse(&g.0).is_some());
        }
        assert!(Identifier::parse("abc123").is_some());
    }

    #[test]
    fn payload_is_platform_or_root_of_domain() {
        let mk = |domain: bool| Qrcode {
            id: QrcodeId(1),
            tenant_id: TenantId(1),
            owner_user_id: None,
            label: "x".into(),
            render: RenderOptions::default(),
            kind: QrKind::Dynamic(Dynamic {
                identifier: Identifier("abc123".into()),
                domain_id: domain.then_some(DomainId(4)),
                target: Url::parse("https://t.example/").unwrap(),
                state: QrState::Enabled,
                scan_count: 0,
            }),
            created_by: UserId(1),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        assert_eq!(
            mk(false).payload("https://qr.test/r/"),
            "https://qr.test/r/abc123"
        );
        assert_eq!(
            mk(true).payload_on("https://qr.test/r", Some("go.example.com")),
            "https://go.example.com/abc123"
        );
    }
}

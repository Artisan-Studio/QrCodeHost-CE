//! Domains that serve a tenant's dynamic codes (hosted "custom domains").
//! See docs/architecture/tenancy-and-auth.md. The model is core so CE and
//! hosted share it; CE never creates one, so CE resolves every scan against
//! the instance-default namespace.

use crate::ids::{DomainId, TenantId, UserId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DomainKind {
    /// Brought by the user; verified by a TXT record.
    Custom,
    /// A subdomain we manage on the user's behalf.
    Linked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DomainStatus {
    Pending,
    Verifying,
    /// Serves scans. Only active domains resolve.
    Active,
    Failed,
    /// Gone; the fqdn may be registered again.
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Domain {
    pub id: DomainId,
    pub tenant_id: TenantId,
    pub owner_user_id: UserId,
    /// Normalized: see [`normalize_fqdn`].
    pub fqdn: String,
    pub kind: DomainKind,
    pub status: DomainStatus,
    /// The TXT record text the user must publish.
    pub verification_txt: String,
    pub verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewDomain {
    pub owner_user_id: UserId,
    pub fqdn: String,
    pub kind: DomainKind,
    pub verification_txt: String,
}

/// Lowercases, trims and drops one trailing dot; `None` unless the result is
/// an ASCII hostname of at least two labels (`a-z0-9-`, 1–63 chars, no
/// leading/trailing hyphen, at most 253 total). IDNs must arrive punycoded.
pub fn normalize_fqdn(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    let s = s.strip_suffix('.').unwrap_or(&s);
    if s.is_empty() || s.len() > 253 {
        return None;
    }
    let mut labels = 0;
    for l in s.split('.') {
        let ok = !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return None;
        }
        labels += 1;
    }
    (labels >= 2).then(|| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::normalize_fqdn as n;

    #[test]
    fn normalizes_and_rejects() {
        assert_eq!(n(" Go.Example.COM. ").as_deref(), Some("go.example.com"));
        assert_eq!(
            n("xn--bcher-kva.example").as_deref(),
            Some("xn--bcher-kva.example")
        );
        for bad in [
            "",
            "localhost",
            "a..b",
            "-a.b",
            "a-.b",
            "a_b.c",
            "a.b:80",
            "ü.de",
            ".",
        ] {
            assert_eq!(n(bad), None, "{bad:?}");
        }
        assert_eq!(n(&format!("{}.com", "a".repeat(64))), None);
    }
}

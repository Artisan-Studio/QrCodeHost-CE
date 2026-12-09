//! Builds a [`ScanMeta`] from a request. The IP and User-Agent are used
//! here and dropped; only the derived values reach the repository.

use crate::proxy::client_ip;
use crate::state::AppState;
use axum::http::{header, Extensions, HeaderMap};
use chrono::Utc;
use qr_core::{classify_user_agent, ScanMeta};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::net::IpAddr;

/// Never fails: anything that can't be worked out is left `None`
/// (a failed salt fetch is logged and costs only the visitor hash).
pub async fn scan_meta(state: &AppState, headers: &HeaderMap, ext: &Extensions) -> ScanMeta {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let (device, os) = classify_user_agent(ua);
    let ip: Option<IpAddr> = client_ip(headers, ext, state.config.trust_proxy)
        .parse()
        .ok();
    let country = match (&state.geo, ip) {
        (Some(g), Some(ip)) => g.country(ip),
        _ => None,
    };
    let visitor = match ip {
        Some(ip) => {
            let mut candidate = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut candidate);
            match state
                .resolver
                .daily_salt(Utc::now().date_naive(), candidate)
                .await
            {
                Ok(salt) => Some(visitor_hash(&salt, ip, ua)),
                Err(e) => {
                    tracing::error!(error = %e, "scan salt unavailable");
                    None
                }
            }
        }
        None => None,
    };
    ScanMeta {
        device: Some(device),
        os: Some(os),
        country,
        visitor,
    }
}

/// First 128 bits of SHA-256(salt ‖ ip ‖ 0 ‖ ua), hex.
pub fn visitor_hash(salt: &[u8; 32], ip: IpAddr, ua: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(ip.to_string().as_bytes());
    h.update([0]);
    h.update(ua.as_bytes());
    h.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visitor_hash_depends_on_every_input() {
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        let a = visitor_hash(&[1; 32], ip, "ua");
        assert_eq!(a.len(), 32);
        assert_eq!(a, visitor_hash(&[1; 32], ip, "ua"));
        assert_ne!(a, visitor_hash(&[2; 32], ip, "ua"));
        assert_ne!(
            a,
            visitor_hash(&[1; 32], "203.0.113.10".parse().unwrap(), "ua")
        );
        assert_ne!(a, visitor_hash(&[1; 32], ip, "ub"));
    }
}

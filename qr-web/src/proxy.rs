//! Client IP / scheme, honouring `X-Forwarded-*` ONLY when
//! `Config::trust_proxy` is set.

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};
use std::net::SocketAddr;

/// Best-effort client address as a string.
///
/// * `trust_proxy == false`: the TCP peer (needs the binary to serve with
///   `into_make_service_with_connect_info::<SocketAddr>()`), else `"unknown"`.
///   `X-Forwarded-For` is ignored, so clients cannot spoof it.
/// * `trust_proxy == true`: the RIGHTMOST `X-Forwarded-For` entry, i.e. the
///   one appended by our own (single) trusted proxy hop; entries to its
///   left are client-controlled and ignored.
pub fn client_ip(headers: &HeaderMap, ext: &Extensions, trust_proxy: bool) -> String {
    if trust_proxy {
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() < 64)
        {
            return ip.to_owned();
        }
    }
    ext.get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// Was the original request HTTPS? Only believes `X-Forwarded-Proto`
/// when `trust_proxy`.
pub fn is_https(headers: &HeaderMap, trust_proxy: bool) -> bool {
    trust_proxy
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("https"))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_headers_only_when_trusted() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "6.6.6.6, 10.0.0.1".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        let ext = Extensions::new();
        assert_eq!(client_ip(&h, &ext, true), "10.0.0.1");
        assert_eq!(client_ip(&h, &ext, false), "unknown");
        assert!(is_https(&h, true));
        assert!(!is_https(&h, false));
    }
}

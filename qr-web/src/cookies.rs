//! Minimal cookie read/write. We only ever need three cookies, so no
//! cookie-jar dependency.

use axum::http::{header, HeaderMap, HeaderValue};

pub const SESSION_COOKIE: &str = "qr_session";
pub const REMEMBER_COOKIE: &str = "qr_remember";
pub const FLASH_COOKIE: &str = "flash";

/// Value of the first cookie named `name`, if any.
pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for h in headers.get_all(header::COOKIE) {
        let Ok(s) = h.to_str() else { continue };
        for part in s.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k == name {
                    return Some(v.to_owned());
                }
            }
        }
    }
    None
}

/// Build a `Set-Cookie` value: HttpOnly, SameSite=Lax, Path=/.
/// `max_age_secs = None` makes a session cookie. Values must already be
/// cookie-safe (all ours are base64url / digits / dots).
pub fn set_cookie(name: &str, value: &str, max_age_secs: Option<i64>, secure: bool) -> String {
    let mut s = format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax");
    if let Some(m) = max_age_secs {
        s.push_str(&format!("; Max-Age={}", m.max(0)));
    }
    if secure {
        s.push_str("; Secure");
    }
    s
}

pub fn clear_cookie(name: &str, secure: bool) -> String {
    set_cookie(name, "", Some(0), secure)
}

pub fn append_set_cookies(headers: &mut HeaderMap, cookies: &[String]) {
    for c in cookies {
        if let Ok(v) = HeaderValue::from_str(c) {
            headers.append(header::SET_COOKIE, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_build() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "a=1; qr_session=abc; b=2".parse().unwrap());
        assert_eq!(get_cookie(&h, "qr_session").as_deref(), Some("abc"));
        assert_eq!(get_cookie(&h, "nope"), None);
        let c = set_cookie("x", "y", Some(60), true);
        assert!(c.contains("HttpOnly") && c.contains("SameSite=Lax") && c.contains("Secure"));
        assert!(c.contains("Path=/") && c.contains("Max-Age=60"));
        assert!(!set_cookie("x", "y", None, false).contains("Secure"));
        assert!(clear_cookie("x", false).contains("Max-Age=0"));
    }
}

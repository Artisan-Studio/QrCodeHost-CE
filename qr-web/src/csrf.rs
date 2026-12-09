//! CSRF enforcement for the authenticated router.
//!
//! A per-session token (`Session::csrf_token`) is required on every
//! POST/PUT/PATCH/DELETE, supplied as, in order of preference:
//!
//!   1. header `X-CSRF-Token` (HTMX: set once via `hx-headers` on `<body>`,
//!      which `layout::page` does for you),
//!   2. form field `csrf_token` in an `application/x-www-form-urlencoded` body,
//!   3. query parameter `csrf_token` (the only option for `multipart/form-data`
//!      uploads, whose bodies are not buffered; use `csrf::action_url`).
//!
//! Comparison is constant-time.

use crate::error::WebError;
use crate::token::ct_eq;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, Method};

pub const HEADER: &str = "x-csrf-token";
pub const FIELD: &str = "csrf_token";
const MAX_FORM_BYTES: usize = 1024 * 1024;

pub fn is_mutating(m: &Method) -> bool {
    matches!(
        *m,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

/// Constant-time check of a presented token against the session's token.
/// An empty expected token never matches.
pub fn tokens_match(expected: &str, presented: &str) -> bool {
    !expected.is_empty() && ct_eq(expected, presented)
}

/// Append `?csrf_token=...` / `&csrf_token=...` to a form `action` for
/// multipart uploads. The token is base64url, so no escaping is needed.
pub fn action_url(base: &str, token: &str) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{FIELD}={token}")
}

fn from_query(q: Option<&str>) -> Option<String> {
    form_urlencoded::parse(q?.as_bytes())
        .find(|(k, _)| k == FIELD)
        .map(|(_, v)| v.into_owned())
}

/// Verify `req` carries the right token; returns the request (body
/// re-attached if it had to be buffered) or a 403.
pub async fn enforce(req: Request, expected: &str) -> Result<Request, WebError> {
    if let Some(h) = req.headers().get(HEADER).and_then(|v| v.to_str().ok()) {
        return if tokens_match(expected, h) {
            Ok(req)
        } else {
            Err(WebError::csrf())
        };
    }
    let is_form = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.starts_with("application/x-www-form-urlencoded"))
        .unwrap_or(false);
    if is_form {
        let (parts, body) = req.into_parts();
        let bytes = axum::body::to_bytes(body, MAX_FORM_BYTES)
            .await
            .map_err(|_| WebError::csrf())?;
        let presented = form_urlencoded::parse(&bytes)
            .find(|(k, _)| k == FIELD)
            .map(|(_, v)| v.into_owned());
        let ok = presented
            .map(|p| tokens_match(expected, &p))
            .unwrap_or(false);
        return if ok {
            Ok(Request::from_parts(parts, Body::from(bytes)))
        } else {
            Err(WebError::csrf())
        };
    }
    match from_query(req.uri().query()) {
        Some(p) if tokens_match(expected, &p) => Ok(req),
        _ => Err(WebError::csrf()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare() {
        assert!(tokens_match("abc", "abc"));
        assert!(!tokens_match("abc", "abd"));
        assert!(!tokens_match("abc", ""));
        assert!(!tokens_match("", ""));
    }

    #[test]
    fn action_url_appends() {
        assert_eq!(action_url("/a", "t"), "/a?csrf_token=t");
        assert_eq!(action_url("/a?x=1", "t"), "/a?x=1&csrf_token=t");
    }

    #[tokio::test]
    async fn header_form_and_query_paths() {
        let mk = |b: Request| async move { enforce(b, "tok").await.is_ok() };
        let r = Request::post("/x")
            .header(HEADER, "tok")
            .body(Body::empty())
            .unwrap();
        assert!(mk(r).await);
        let r = Request::post("/x")
            .header(HEADER, "bad")
            .body(Body::empty())
            .unwrap();
        assert!(!mk(r).await);
        let r = Request::post("/x")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("a=1&csrf_token=tok"))
            .unwrap();
        let r = enforce(r, "tok").await.unwrap();
        let body = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"a=1&csrf_token=tok", "body is re-attached");
        let r = Request::post("/x")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("a=1"))
            .unwrap();
        assert!(!mk(r).await);
        let r = Request::post("/x?csrf_token=tok")
            .body(Body::empty())
            .unwrap();
        assert!(mk(r).await);
        let r = Request::post("/x").body(Body::empty()).unwrap();
        assert!(!mk(r).await);
    }
}

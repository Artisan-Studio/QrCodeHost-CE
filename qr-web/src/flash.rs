//! One-shot flash messages (success / failure / info), carried in a
//! short-lived cookie `flash` (base64url JSON) and cleared when the next
//! non-redirect response is produced. The text is always HTML-escaped on
//! render; the cookie is unsigned, so a client can only forge messages
//! shown to itself.

use crate::cookies::{get_cookie, set_cookie, FLASH_COOKIE};
use axum::extract::{FromRequestParts, Request};
use axum::http::{header, request::Parts, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlashKind {
    Success,
    Failure,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashMessage {
    pub kind: FlashKind,
    pub text: String,
}

impl FlashMessage {
    fn new(kind: FlashKind, text: impl Into<String>) -> Self {
        let mut text: String = text.into();
        if text.chars().count() > 400 {
            text = text.chars().take(400).collect();
        }
        FlashMessage { kind, text }
    }
    pub fn success(text: impl Into<String>) -> Self {
        Self::new(FlashKind::Success, text)
    }
    pub fn failure(text: impl Into<String>) -> Self {
        Self::new(FlashKind::Failure, text)
    }
    pub fn info(text: impl Into<String>) -> Self {
        Self::new(FlashKind::Info, text)
    }
}

/// `Set-Cookie` value carrying `msgs` for the next request.
pub fn flash_cookie(msgs: &[FlashMessage]) -> String {
    let json = serde_json::to_vec(msgs).unwrap_or_default();
    set_cookie(FLASH_COOKIE, &URL_SAFE_NO_PAD.encode(json), Some(60), false)
}

/// Decode the flash cookie from request headers (empty if absent/garbled).
pub fn parse_flash(headers: &axum::http::HeaderMap) -> Vec<FlashMessage> {
    get_cookie(headers, FLASH_COOKIE)
        .and_then(|v| URL_SAFE_NO_PAD.decode(v).ok())
        .and_then(|b| serde_json::from_slice::<Vec<FlashMessage>>(&b).ok())
        .map(|mut v| {
            v.truncate(5);
            v
        })
        .unwrap_or_default()
}

/// 303 redirect to `to` that carries `msg` to the next page.
pub fn redirect_with_flash(to: &str, msg: FlashMessage) -> Response {
    let mut resp = Redirect::to(to).into_response();
    if let Ok(v) = HeaderValue::from_str(&flash_cookie(&[msg])) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

/// Extractor: the messages to show on this request (never fails).
#[derive(Debug, Clone, Default)]
pub struct Flashes(pub Vec<FlashMessage>);

#[axum::async_trait]
impl<S: Send + Sync> FromRequestParts<S> for Flashes {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Flashes(parse_flash(&parts.headers)))
    }
}

/// Outer middleware: when a request arrived with a flash cookie, clear it
/// on the response unless that response is itself a redirect (the message
/// was not displayed yet) or sets a fresh flash.
pub async fn flash_middleware(req: Request, next: Next) -> Response {
    let had = get_cookie(req.headers(), FLASH_COOKIE).is_some();
    let mut resp = next.run(req).await;
    if had {
        let redirected = resp.status().is_redirection() || resp.status() == StatusCode::SEE_OTHER;
        let sets_flash = resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| v.to_str().map(|s| s.starts_with("flash=")).unwrap_or(false));
        if !redirected && !sets_flash {
            let clear = set_cookie(FLASH_COOKIE, "", Some(0), false);
            if let Ok(v) = HeaderValue::from_str(&clear) {
                resp.headers_mut().append(header::SET_COOKIE, v);
            }
        }
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_roundtrip() {
        let c = flash_cookie(&[FlashMessage::success("Saved <b>")]);
        let value = c.split(';').next().unwrap().to_owned();
        let mut h = axum::http::HeaderMap::new();
        h.insert(header::COOKIE, value.parse().unwrap());
        let got = parse_flash(&h);
        assert_eq!(got, vec![FlashMessage::success("Saved <b>")]);
        let mut bad = axum::http::HeaderMap::new();
        bad.insert(header::COOKIE, "flash=%%%".parse().unwrap());
        assert!(parse_flash(&bad).is_empty());
    }
}

//! Public resolver: `GET /r/:identifier` and the legacy PHP URL
//! `GET /read.php?id=<identifier>` (printed codes from the PHP app encode
//! `BASE_URL/read.php?id=IDENT` and must keep working).
//!
//! Outcomes: junk identifier / unknown code => 404; disabled => 410 with a
//! small "link disabled" page (Gone: the link exists but is deliberately
//! off, and caches/crawlers should not treat it as a redirect); enabled =>
//! scan recorded (failures logged, never block the redirect) and a real
//! HTTP 302 to the target, only for http/https targets. All responses are
//! `Cache-Control: no-store` + `Referrer-Policy: no-referrer`.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{html, Markup};
use qr_core::{Identifier, QrState};
use qr_web::{bare_page, AppState};
use std::collections::HashMap;

pub(crate) async fn by_path(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(identifier): Path<String>,
) -> Response {
    resolve(&state, &method, &headers, &identifier).await
}

pub(crate) async fn legacy(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    match q.get("id") {
        Some(id) => resolve(&state, &method, &headers, id.trim()).await,
        None => finish(message(
            &state,
            StatusCode::BAD_REQUEST,
            "Missing id parameter",
        )),
    }
}

fn host_of(headers: &HeaderMap) -> Option<String> {
    let h = headers
        .get(header::HOST)?
        .to_str()
        .ok()?
        .trim()
        .to_ascii_lowercase();
    let h = match h.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or("").to_owned(),
        None => h.split(':').next().unwrap_or("").to_owned(),
    };
    (!h.is_empty()).then_some(h)
}

async fn resolve(state: &AppState, method: &Method, headers: &HeaderMap, raw_id: &str) -> Response {
    let Some(identifier) = Identifier::parse(raw_id) else {
        return finish(message(state, StatusCode::NOT_FOUND, "QR code not found"));
    };
    let host = host_of(headers);
    let resolved = match state.resolver.resolve(host.as_deref(), &identifier).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "resolver lookup failed");
            return finish(message(
                state,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong. Please try again.",
            ));
        }
    };
    let Some(r) = resolved else {
        return finish(message(state, StatusCode::NOT_FOUND, "QR code not found"));
    };
    if r.state == QrState::Disabled {
        return finish(message(state, StatusCode::GONE, "This link is disabled"));
    }
    // Never redirect to anything but http(s), whatever is stored.
    if !matches!(r.target.scheme(), "http" | "https") {
        return finish(message(state, StatusCode::NOT_FOUND, "Invalid link"));
    }
    // Link previewers send HEAD; don't count those as scans.
    if method != Method::HEAD {
        if let Err(e) = state
            .resolver
            .record_scan(r.qrcode_id, r.tenant_id, chrono::Utc::now())
            .await
        {
            tracing::error!(error = %e, "recording scan failed");
        }
    }
    let Ok(loc) = HeaderValue::from_str(r.target.as_str()) else {
        return finish(message(state, StatusCode::NOT_FOUND, "Invalid link"));
    };
    let mut resp = StatusCode::FOUND.into_response();
    resp.headers_mut().insert(header::LOCATION, loc);
    finish(resp)
}

fn finish(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

fn message(state: &AppState, status: StatusCode, text: &str) -> Response {
    let body: Markup = bare_page(
        &state.config,
        text,
        "hold-transition",
        html! { div class="container pt-5 text-center" { h3 { (text) } } },
    );
    (status, body).into_response()
}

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
//!
//! Two tenant-level overrides (never set in CE):
//! * suspended tenant (abuse) => 410 "disabled", no scan recorded;
//! * `ScanNotice` (the hosted lapse ladder) => HTTP 200 notice page naming
//!   the destination domain; `Delay` redirects via a `Refresh` header after
//!   N seconds, `ClickThrough` only via its button. The scan IS recorded.

use axum::extract::{Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::{html, Markup};
use qr_core::{Identifier, QrState, ScanNotice, TenantStatus};
use qr_web::{bare_page, AppState};
use std::collections::HashMap;

pub(crate) async fn by_path(
    State(state): State<AppState>,
    Path(identifier): Path<String>,
    req: Request,
) -> Response {
    resolve(&state, &req.into_parts().0, &identifier).await
}

pub(crate) async fn legacy(
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
    req: Request,
) -> Response {
    match q.get("id") {
        Some(id) => resolve(&state, &req.into_parts().0, id.trim()).await,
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

async fn resolve(state: &AppState, req: &Parts, raw_id: &str) -> Response {
    let (method, headers) = (&req.method, &req.headers);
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
    if r.tenant_status == TenantStatus::Suspended {
        return finish(message(
            state,
            StatusCode::GONE,
            "This QR code has been disabled",
        ));
    }
    if r.state == QrState::Disabled {
        return finish(message(state, StatusCode::GONE, "This link is disabled"));
    }
    // Never redirect to anything but http(s), whatever is stored.
    if !matches!(r.target.scheme(), "http" | "https") {
        return finish(message(state, StatusCode::NOT_FOUND, "Invalid link"));
    }
    // Link previewers send HEAD; don't count those as scans.
    if method != Method::HEAD {
        let meta = qr_web::scan::scan_meta(state, headers, &req.extensions).await;
        if let Err(e) = state
            .resolver
            .record_scan(r.qrcode_id, r.tenant_id, chrono::Utc::now(), &meta)
            .await
        {
            tracing::error!(error = %e, "recording scan failed");
        }
    }
    let Ok(loc) = HeaderValue::from_str(r.target.as_str()) else {
        return finish(message(state, StatusCode::NOT_FOUND, "Invalid link"));
    };
    match r.notice.normalized() {
        ScanNotice::None => {}
        notice => return finish(notice_page(state, &r.target, notice)),
    }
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

/// The lapse-ladder notice: honest about billing, never shames the owner by
/// name, always shows where the scan is going, and still gets you there.
fn notice_page(state: &AppState, target: &url::Url, notice: ScanNotice) -> Response {
    let domain = target.host_str().unwrap_or("the destination");
    let login = format!("{}/login", state.config.base_url.trim_end_matches('/'));
    let body = html! {
        div class="container pt-5" style="max-width: 36rem;" {
            div class="card card-outline card-warning" {
                div class="card-body text-center" {
                    h4 class="mb-3" { "The subscription for this QR code is unpaid." }
                    p { "We don't break printed codes, so you'll still get where you're going:" }
                    @match notice {
                        ScanNotice::Delay { seconds } => {
                            p class="lead" {
                                strong { (domain) } " in " span id="qr-countdown" { (seconds) } " seconds."
                            }
                            script { (maud::PreEscaped("(function(){var e=document.getElementById('qr-countdown');if(!e)return;var n=+e.textContent;var t=setInterval(function(){n=Math.max(0,n-1);e.textContent=n;if(!n)clearInterval(t);},1000);})();")) }
                            p class="small text-muted" { "Not redirected? " a href=(target.as_str()) rel="noopener noreferrer nofollow" { "Continue to " (domain) } }
                        }
                        _ => {
                            p class="lead" { strong { (domain) } }
                            a class="btn btn-primary btn-lg mb-3" href=(target.as_str()) rel="noopener noreferrer nofollow" {
                                "Continue to " (domain)
                            }
                        }
                    }
                    p class="mt-3 mb-0" { em { "Is this your code? " a href=(login) { "Sign in to renew." } } }
                }
            }
        }
    };
    let page = bare_page(&state.config, "QR code notice", "hold-transition", body);
    let mut resp = (StatusCode::OK, page).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    if let ScanNotice::Delay { seconds } = notice {
        if let Ok(v) = HeaderValue::from_str(&format!("{seconds}; url={}", target.as_str())) {
            h.insert(header::REFRESH, v);
        }
    }
    resp
}

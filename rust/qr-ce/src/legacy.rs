//! Permanent redirects from the PHP app's page URLs (`users.php`, ...) to
//! their Rust equivalents, so bookmarks and links survive a migration.
//!
//! Scope, deliberately narrow:
//! * GET only. The old POST endpoints (`authenticate.php`, `bulk_action.php`,
//!   form posts) cannot map onto the CSRF-protected Rust handlers, so they are
//!   not redirected. Old forms are replaced by the new pages.
//! * `read.php` is NOT here: it is a real route served by the qrcodes module
//!   because printed QR codes encode it.
//! * Mounted as public routes. A redirect reveals nothing; the target page
//!   enforces authentication itself.
//! * Targets are compile-time constants, so a request can never choose where
//!   it is redirected to (no open redirect). The query string is copied
//!   verbatim and only if it forms a valid header value.

use axum::extract::RawQuery;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use qr_web::{AppState, Module};

/// `(old PHP path, new path)`. The query string is carried over unchanged
/// (`?edit=true&id=5`, `search_str`, `order_by`, `order_dir` and `page` keep
/// their meaning).
const SIMPLE: &[(&str, &str)] = &[
    ("/index.php", "/"),
    ("/login.php", "/login"),
    ("/dynamic_qrcodes.php", "/dynamic_qrcodes"),
    ("/dynamic_qrcode.php", "/dynamic_qrcode"),
    ("/static_qrcodes.php", "/static_qrcodes"),
    ("/users.php", "/users"),
    ("/user.php", "/user"),
    // These two were action endpoints; a GET has nothing to do any more.
    ("/logout.php", "/"),
    ("/authenticate.php", "/login"),
];

/// The PHP static form page took `?type=<name>` to pick a tab; the Rust app
/// has one page per type. Only these exact names are honoured.
const STATIC_TYPES: &[&str] = &[
    "text", "email", "phone", "sms", "whatsapp", "skype", "location", "vcard", "event", "bookmark",
    "wifi", "paypal", "bitcoin", "2fa",
];

fn with_query(path: &str, query: Option<&str>) -> String {
    match query.filter(|q| !q.is_empty()) {
        Some(q) => format!("{path}?{q}"),
        None => path.to_owned(),
    }
}

/// 308 Permanent Redirect. If the copied query string is not a valid header
/// value, fall back to the bare path rather than failing the request.
fn redirect(path: &str, query: Option<&str>) -> Response {
    let full = with_query(path, query);
    let value = HeaderValue::try_from(full.as_str())
        .or_else(|_| HeaderValue::try_from(path))
        .expect("redirect targets are constant ASCII paths");
    (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, value)]).into_response()
}

/// Value of the `type` parameter, compared as-is (no decoding), or `None`.
fn static_type(query: Option<&str>) -> Option<&'static str> {
    let q = query?;
    let mut has_edit = false;
    let mut ty = None;
    for pair in q.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "edit" => has_edit = true,
            "type" => ty = STATIC_TYPES.iter().copied().find(|t| *t == v),
            _ => {}
        }
    }
    if has_edit {
        None
    } else {
        ty
    }
}

/// The redirect router, generic over app state so it can be tested alone.
pub fn router<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let mut r = Router::new();
    for &(old, new) in SIMPLE {
        r = r.route(
            old,
            get(move |RawQuery(q): RawQuery| async move { redirect(new, q.as_deref()) }),
        );
    }
    r.route(
        "/static_qrcode.php",
        get(|RawQuery(q): RawQuery| async move {
            match static_type(q.as_deref()) {
                // `?type=wifi` -> that type's form (the type is allow-listed
                // above and used only to pick one of these constants).
                Some(t) => redirect(&format!("/static_qrcode/new/{t}"), None),
                None => redirect("/static_qrcode", q.as_deref()),
            }
        }),
    )
}

/// Mounts [`router`] as public routes. Add it to `modules()` for CE builds
/// that should keep old links working.
#[derive(Default)]
pub struct LegacyPhpModule;

impl Module for LegacyPhpModule {
    fn name(&self) -> &'static str {
        "legacy_php"
    }

    fn routes(&self) -> Router<AppState> {
        Router::new()
    }

    fn public_routes(&self) -> Router<AppState> {
        router()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn get_loc(uri: &str) -> (StatusCode, Option<String>) {
        let resp = router::<()>()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let loc = resp
            .headers()
            .get(header::LOCATION)
            .map(|v| v.to_str().unwrap().to_owned());
        (resp.status(), loc)
    }

    #[tokio::test]
    async fn simple_pages_redirect_permanently_and_keep_the_query() {
        for (old, new) in SIMPLE {
            let (s, l) = get_loc(old).await;
            assert_eq!(s, StatusCode::PERMANENT_REDIRECT, "{old}");
            assert_eq!(l.as_deref(), Some(*new), "{old}");
        }
        let (_, l) = get_loc("/dynamic_qrcode.php?edit=true&id=5").await;
        assert_eq!(l.as_deref(), Some("/dynamic_qrcode?edit=true&id=5"));
        let (_, l) = get_loc("/users.php?search_str=bob&order_by=username&page=2").await;
        assert_eq!(
            l.as_deref(),
            Some("/users?search_str=bob&order_by=username&page=2")
        );
    }

    #[tokio::test]
    async fn static_form_type_maps_to_its_page_only_when_allow_listed() {
        let (_, l) = get_loc("/static_qrcode.php?type=wifi").await;
        assert_eq!(l.as_deref(), Some("/static_qrcode/new/wifi"));
        let (_, l) = get_loc("/static_qrcode.php?type=2fa").await;
        assert_eq!(l.as_deref(), Some("/static_qrcode/new/2fa"));
        // edit wins over type; unknown / hostile types fall back to the picker.
        let (_, l) = get_loc("/static_qrcode.php?edit=true&id=3&type=wifi").await;
        assert_eq!(
            l.as_deref(),
            Some("/static_qrcode?edit=true&id=3&type=wifi")
        );
        for bad in [
            "type=../../etc",
            "type=wifi/../x",
            "type=%2F%2Fevil.com",
            "type=",
        ] {
            let (_, l) = get_loc(&format!("/static_qrcode.php?{bad}")).await;
            let l = l.unwrap();
            assert!(l.starts_with("/static_qrcode?"), "{bad} -> {l}");
        }
        let (_, l) = get_loc("/static_qrcode.php").await;
        assert_eq!(l.as_deref(), Some("/static_qrcode"));
    }

    #[tokio::test]
    async fn redirects_are_never_off_site() {
        // No input can make the Location anything but a constant path + the
        // original query, so it can never start with a scheme or `//`.
        for q in ["next=//evil.com", "url=https://evil.com", "id=1%0d%0aX:1"] {
            let (_, l) = get_loc(&format!("/users.php?{q}")).await;
            let l = l.unwrap();
            assert!(l.starts_with("/users"), "{l}");
            assert!(!l.starts_with("//"), "{l}");
        }
    }

    #[tokio::test]
    async fn post_is_not_redirected() {
        let resp = router::<()>()
            .oneshot(Request::post("/users.php").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
}

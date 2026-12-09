//! Composer + auth flow against the in-memory fakes from qr-web::testing.

use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use axum::routing::{get, post};
use axum::Router;
use http_body_util::BodyExt;
use maud::html;
use qr_core::Role;
use qr_mod_auth::{seed_super_user, throttle::LoginThrottle, AuthModule};
use qr_web::testing::{app_state, FakeStore};
use qr_web::{build, AppState, Config, Module, NavEntry, PageContext};
use std::sync::Arc;
use tower::ServiceExt;

struct Protected;
impl Module for Protected {
    fn name(&self) -> &'static str {
        "protected"
    }
    fn routes(&self) -> Router<AppState> {
        Router::new()
            .route(
                "/secret",
                get(|page: PageContext| async move {
                    page.render("Secret", html! { p { "TOP-SECRET-BODY" } })
                }),
            )
            .route("/secret/do", post(|| async { "done" }))
    }
    fn nav(&self) -> Vec<NavEntry> {
        vec![
            NavEntry::new("Secret page", "/secret")
                .icon("fa-lock")
                .order(10),
            NavEntry::new("Admin only", "/admin")
                .order(20)
                .required_role(Role::Super),
        ]
    }
}

struct Harness {
    app: Router,
    store: Arc<FakeStore>,
}

async fn harness() -> Harness {
    let (state, store) = app_state(Config::default());
    let modules: Vec<Box<dyn Module>> = vec![Box::new(AuthModule::default()), Box::new(Protected)];
    Harness {
        app: build(modules, state).await,
        store,
    }
}

async fn harness_with(module: AuthModule) -> Harness {
    let (state, store) = app_state(Config::default());
    let modules: Vec<Box<dyn Module>> = vec![Box::new(module), Box::new(Protected)];
    Harness {
        app: build(modules, state).await,
        store,
    }
}

async fn body(r: Response<Body>) -> String {
    String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

/// `name=value` pairs of all Set-Cookie headers that set a non-empty value.
fn cookies(r: &Response<Body>) -> Vec<(String, String)> {
    r.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            let first = v.to_str().ok()?.split(';').next()?.to_owned();
            let (k, val) = first.split_once('=')?;
            (!val.is_empty()).then(|| (k.to_owned(), val.to_owned()))
        })
        .collect()
}

fn cookie_header(cs: &[(String, String)]) -> String {
    cs.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn get_req(uri: &str, cookie: Option<&str>) -> Request<Body> {
    let mut b = Request::get(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    b.body(Body::empty()).unwrap()
}

fn form_post(uri: &str, cookie: Option<&str>, form: &str) -> Request<Body> {
    let mut b =
        Request::post(uri).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    b.body(Body::from(form.to_owned())).unwrap()
}

async fn login(h: &Harness, user: &str, pass: &str, remember: bool) -> Response<Body> {
    let mut f = format!("username={user}&password={pass}");
    if remember {
        f.push_str("&remember=on");
    }
    h.app
        .clone()
        .oneshot(form_post("/login", None, &f))
        .await
        .unwrap()
}

/// Extract the csrf token from the rendered page's `<meta name="csrf-token">`.
fn csrf_from(html: &str) -> String {
    let m = "name=\"csrf-token\" content=\"";
    let s = html.find(m).expect("csrf meta") + m.len();
    html[s..s + html[s..].find('"').unwrap()].to_owned()
}

#[tokio::test]
async fn unauthenticated_get_redirects_with_no_protected_body() {
    let h = harness().await;
    let r = h
        .app
        .clone()
        .oneshot(get_req("/secret", None))
        .await
        .unwrap();
    assert!(r.status().is_redirection());
    assert_eq!(r.headers()[header::LOCATION], "/login");
    let b = body(r).await;
    assert!(!b.contains("TOP-SECRET"), "handler must not have run");

    // HTMX gets 401 + HX-Redirect rather than a swappable redirect.
    let req = Request::get("/secret")
        .header("hx-request", "true")
        .body(Body::empty())
        .unwrap();
    let r = h.app.clone().oneshot(req).await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(r.headers()["hx-redirect"], "/login");

    // Unauthenticated POST also never reaches the handler.
    let r = h
        .app
        .clone()
        .oneshot(form_post("/secret/do", None, "x=1"))
        .await
        .unwrap();
    assert!(r.status().is_redirection());
}

#[tokio::test]
async fn login_page_renders_and_healthz_and_assets_are_public() {
    let h = harness().await;
    let r = h
        .app
        .clone()
        .oneshot(get_req("/login", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let b = body(r).await;
    assert!(
        b.contains("login-box")
            && b.contains("name=\"username\"")
            && b.contains("name=\"remember\"")
    );
    let r = h
        .app
        .clone()
        .oneshot(get_req("/healthz", None))
        .await
        .unwrap();
    assert_eq!(body(r).await, "ok");
    let r = h
        .app
        .clone()
        .oneshot(get_req("/dist/css/none.css", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND); // not a redirect to /login
}

#[tokio::test]
async fn bad_credentials_are_generic_and_issue_no_session() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    for (u, p) in [("alice", "wrong"), ("nobody", "whatever")] {
        let r = login(&h, u, p, false).await;
        assert!(r.status().is_redirection());
        assert_eq!(r.headers()[header::LOCATION], "/login");
        let cs = cookies(&r);
        assert!(
            cs.iter().all(|(k, _)| k == "flash"),
            "only a flash cookie: {cs:?}"
        );
        let page = h
            .app
            .clone()
            .oneshot(get_req("/login", Some(&cookie_header(&cs))))
            .await
            .unwrap();
        // flash consumed (cleared) on this render
        assert!(page
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| v.to_str().unwrap().contains("Max-Age=0")));
        assert!(body(page).await.contains("Invalid username or password"));
    }
    assert_eq!(h.store.session_count(), 0);
}

#[tokio::test]
async fn login_grants_access_with_correct_cookie_flags() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    let r = login(&h, "alice", "s3cret-pass", false).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(r.headers()[header::LOCATION], "/");
    let raw = r
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .find(|c| c.starts_with("qr_session="))
        .unwrap();
    assert!(raw.contains("HttpOnly") && raw.contains("SameSite=Lax") && raw.contains("Path=/"));
    let cs = cookies(&r);
    let token = &cs.iter().find(|(k, _)| k == "qr_session").unwrap().1;
    assert!(token.len() >= 43);
    assert_eq!(h.store.session_count(), 1);

    let ck = cookie_header(&cs);
    let r = h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&ck)))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    let b = body(r).await;
    assert!(b.contains("TOP-SECRET-BODY") && b.contains("alice"));
    assert!(
        b.contains("Secret page") && b.contains("Admin only"),
        "super sees both nav entries"
    );
    assert!(b.contains("action=\"/logout\"") && b.contains("hx-headers"));
    assert!(
        b.contains("/plugins/jquery/jquery.min.js") && b.contains("/dist/css/adminlte.min.css")
    );
}

#[tokio::test]
async fn login_by_email_and_member_nav_is_filtered() {
    let h = harness().await;
    h.store.add_user("bob", "bobs-password", Role::Member);
    let r = login(&h, "bob%40example.test", "bobs-password", false).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let ck = cookie_header(&cookies(&r));
    let b = body(
        h.app
            .clone()
            .oneshot(get_req("/secret", Some(&ck)))
            .await
            .unwrap(),
    )
    .await;
    assert!(b.contains("Secret page"));
    assert!(!b.contains("Admin only"), "required_role hides the entry");
}

#[tokio::test]
async fn login_regenerates_session_and_kills_the_old_one() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    let first = cookie_header(&cookies(&login(&h, "alice", "s3cret-pass", false).await));
    // Log in again while presenting the earlier cookie.
    let r = h
        .app
        .clone()
        .oneshot(form_post(
            "/login",
            Some(&first),
            "username=alice&password=s3cret-pass",
        ))
        .await
        .unwrap();
    let second = cookie_header(&cookies(&r));
    assert_ne!(first, second);
    assert_eq!(h.store.session_count(), 1, "old session deleted");
    let r = h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&first)))
        .await
        .unwrap();
    assert!(r.status().is_redirection());
}

#[tokio::test]
async fn post_requires_csrf_header_or_field() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    let ck = cookie_header(&cookies(&login(&h, "alice", "s3cret-pass", false).await));
    let page = body(
        h.app
            .clone()
            .oneshot(get_req("/secret", Some(&ck)))
            .await
            .unwrap(),
    )
    .await;
    let t = csrf_from(&page);

    let r = h
        .app
        .clone()
        .oneshot(form_post("/secret/do", Some(&ck), "x=1"))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = h
        .app
        .clone()
        .oneshot(form_post("/secret/do", Some(&ck), "x=1&csrf_token=nope"))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = h
        .app
        .clone()
        .oneshot(form_post(
            "/secret/do",
            Some(&ck),
            &format!("x=1&csrf_token={t}"),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let req = Request::post("/secret/do")
        .header(header::COOKIE, &ck)
        .header("x-csrf-token", &t)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        h.app.clone().oneshot(req).await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn logout_needs_csrf_then_invalidates_the_session() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    let ck = cookie_header(&cookies(&login(&h, "alice", "s3cret-pass", true).await));
    assert_eq!(h.store.remember_count(), 1);
    let t = csrf_from(
        &body(
            h.app
                .clone()
                .oneshot(get_req("/secret", Some(&ck)))
                .await
                .unwrap(),
        )
        .await,
    );

    let r = h
        .app
        .clone()
        .oneshot(form_post("/logout", Some(&ck), ""))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(h.store.session_count(), 1, "bad CSRF must not log out");

    let r = h
        .app
        .clone()
        .oneshot(form_post("/logout", Some(&ck), &format!("csrf_token={t}")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(r.headers()[header::LOCATION], "/login");
    assert_eq!(h.store.session_count(), 0);
    assert_eq!(h.store.remember_count(), 0);
    // Replaying the old cookies gets nothing.
    let r = h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&ck)))
        .await
        .unwrap();
    assert!(r.status().is_redirection());
}

#[tokio::test]
async fn remember_me_restores_session_rotates_and_detects_replay() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    let r = login(&h, "alice", "s3cret-pass", true).await;
    let cs = cookies(&r);
    let remember = cs.iter().find(|(k, _)| k == "qr_remember").unwrap().clone();
    assert_eq!(remember.1.split('.').count(), 3);

    // Only the remember cookie (browser dropped the session cookie).
    let only_remember = cookie_header(std::slice::from_ref(&remember));
    let r = h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&only_remember)))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let cs2 = cookies(&r);
    assert!(cs2.iter().any(|(k, _)| k == "qr_session"));
    let rotated = cs2
        .iter()
        .find(|(k, _)| k == "qr_remember")
        .unwrap()
        .clone();
    assert_ne!(rotated.1, remember.1, "token rotated");

    // The rotated cookie works...
    let r = h
        .app
        .clone()
        .oneshot(get_req(
            "/secret",
            Some(&cookie_header(std::slice::from_ref(&rotated))),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // ...but replaying the first (now stale) cookie is treated as theft.
    let r = h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&only_remember)))
        .await
        .unwrap();
    assert!(r.status().is_redirection());
    assert_eq!(h.store.remember_count(), 0, "series revoked");
}

#[tokio::test]
async fn idle_and_suspended_sessions_are_rejected() {
    let h = harness().await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    let ck = cookie_header(&cookies(&login(&h, "alice", "s3cret-pass", false).await));
    h.store.set_tenant_suspended(true);
    assert!(h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&ck)))
        .await
        .unwrap()
        .status()
        .is_redirection());
    h.store.set_tenant_suspended(false);

    let ck = cookie_header(&cookies(&login(&h, "alice", "s3cret-pass", false).await));
    assert_eq!(
        h.app
            .clone()
            .oneshot(get_req("/secret", Some(&ck)))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    h.store.age_sessions(chrono::Duration::hours(3));
    assert!(h
        .app
        .clone()
        .oneshot(get_req("/secret", Some(&ck)))
        .await
        .unwrap()
        .status()
        .is_redirection());
}

#[tokio::test]
async fn throttle_locks_out_after_repeated_failures() {
    let h = harness_with(AuthModule::with_throttle(LoginThrottle::new(
        3,
        std::time::Duration::from_secs(600),
    )))
    .await;
    h.store.add_user("alice", "s3cret-pass", Role::Super);
    for _ in 0..3 {
        assert!(login(&h, "alice", "bad", false)
            .await
            .status()
            .is_redirection());
    }
    let r = login(&h, "alice", "s3cret-pass", false).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(cookies(&r).iter().all(|(k, _)| k != "qr_session"));
    // A different identifier is unaffected.
    h.store.add_user("carol", "carols-pass", Role::Member);
    assert_eq!(
        login(&h, "carol", "carols-pass", false).await.status(),
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn legacy_php_bcrypt_hash_logs_in_and_is_upgraded() {
    let h = harness().await;
    let php = "$2y$10$92IXUNpkjO0rOQ5byMi.Ye4oKoEa3Ro9llC/.og/at2.uheWG/igi"; // "password"
    h.store.add_user_with_hash("legacy", php, Role::Admin);
    let r = login(&h, "legacy", "password", false).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert!(h.store.first_user_hash().unwrap().starts_with("$argon2id$"));
    // And still works with the new hash.
    assert_eq!(
        login(&h, "legacy", "password", false).await.status(),
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn seed_super_user_is_idempotent() {
    let (state, store) = app_state(Config::default());
    let u = seed_super_user(&state, "root", "pw-pw-pw")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(u.role, Role::Super);
    assert!(u.password_hash.starts_with("$argon2id$"));
    assert!(seed_super_user(&state, "other", "pw")
        .await
        .unwrap()
        .is_none());
    assert_eq!(store.user_count(), 1);
    assert!(seed_super_user(&state, "", "pw").await.is_err());
}

//! Email-link flows (reset password, verify email) against the in-memory fakes.

use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use axum::Router;
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use qr_core::{NewAuthToken, Role, TokenPurpose, User};
use qr_mod_auth::{send_verification, throttle::LoginThrottle, AuthModule};
use qr_web::testing::{app_state, FakeStore, RecordingMailer};
use qr_web::{build, hash_token, AppState, Config, Module};
use std::sync::Arc;
use tower::ServiceExt;

const BASE: &str = "https://qr.example.test";

struct H {
    app: Router,
    state: AppState,
    store: Arc<FakeStore>,
    mailer: Arc<RecordingMailer>,
}

async fn harness_with(module: AuthModule, with_mailer: bool) -> H {
    let (mut state, store) = app_state(Config {
        base_url: BASE.into(),
        ..Config::default()
    });
    let mailer = Arc::new(RecordingMailer::default());
    if with_mailer {
        state.mailer = Some(mailer.clone());
    }
    let modules: Vec<Box<dyn Module>> = vec![Box::new(module)];
    H {
        app: build(modules, state.clone()).await,
        state,
        store,
        mailer,
    }
}

async fn harness() -> H {
    harness_with(AuthModule::default(), true).await
}

async fn body(r: Response<Body>) -> String {
    String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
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

impl H {
    async fn send(&self, r: Request<Body>) -> Response<Body> {
        self.app.clone().oneshot(r).await.unwrap()
    }

    async fn login(&self, user: &str, pass: &str) -> Response<Body> {
        self.send(form_post(
            "/login",
            None,
            &format!("username={user}&password={pass}"),
        ))
        .await
    }

    fn sent(&self) -> Vec<qr_core::Email> {
        self.mailer.sent.lock().unwrap().clone()
    }
}

fn session_cookie(r: &Response<Body>) -> String {
    r.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            let first = v.to_str().ok()?.split(';').next()?.to_owned();
            let (k, val) = first.split_once('=')?;
            (!val.is_empty() && k != "flash").then_some(first)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn link_in(text: &str, path: &str) -> String {
    let start = text.find(&format!("{BASE}{path}")).expect("link in email");
    let rest = &text[start..];
    rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())].to_owned()
}

fn path_of(link: &str) -> String {
    link.strip_prefix(BASE).unwrap().to_owned()
}

fn token_of(link: &str) -> String {
    link.split_once("token=").unwrap().1.to_owned()
}

async fn request_reset(h: &H, email: &str) -> Response<Body> {
    h.send(form_post(
        "/forgot-password",
        None,
        &format!("email={email}"),
    ))
    .await
}

#[tokio::test]
async fn full_reset_flow() {
    let h = harness().await;
    let u = h.store.add_user("alice", "old-password-1", Role::Member);
    let email = u.email.clone().unwrap();

    // Two live sessions plus a remember token.
    let r = h.login("alice", "old-password-1").await;
    assert!(r.status().is_redirection());
    let cookie = session_cookie(&r);
    let r = h
        .send(form_post(
            "/login",
            None,
            "username=alice&password=old-password-1&remember=on",
        ))
        .await;
    assert!(r.status().is_redirection());
    assert_eq!(h.store.session_count(), 2);
    assert_eq!(h.store.remember_count(), 1);

    let r = request_reset(&h, &email).await;
    assert_eq!(r.status(), StatusCode::OK);
    let sent = h.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, email);
    assert!(sent[0].html.is_some());
    let link = link_in(&sent[0].text, "/reset-password");
    let path = path_of(&link);

    // The form shows without consuming the token.
    for _ in 0..2 {
        let r = h.send(get_req(&path, None)).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(body(r).await.contains("name=\"password\""));
    }

    let token = token_of(&link);
    let form = format!("token={token}&password=brand-new-pass&confirm=brand-new-pass");

    // Too short / mismatched: rejected, link still usable.
    let r = h
        .send(form_post(
            "/reset-password",
            None,
            &format!("token={token}&password=short&confirm=short"),
        ))
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let r = h
        .send(form_post(
            "/reset-password",
            None,
            &format!("token={token}&password=brand-new-pass&confirm=different-pass"),
        ))
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let r = h.send(form_post("/reset-password", None, &form)).await;
    assert!(r.status().is_redirection());
    assert_eq!(r.headers()[header::LOCATION], "/login");

    // Link is single-use.
    let r = h.send(form_post("/reset-password", None, &form)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // Sessions and remember tokens are gone; old cookie no longer works.
    assert_eq!(h.store.session_count(), 0);
    assert_eq!(h.store.remember_count(), 0);
    let r = h.send(get_req("/login", Some(&cookie))).await;
    assert_eq!(r.status(), StatusCode::OK, "old session must not redirect");

    // Old password fails, new works.
    let r = h.login("alice", "old-password-1").await;
    assert_eq!(r.headers()[header::LOCATION], "/login");
    let r = h.login("alice", "brand-new-pass").await;
    assert_eq!(r.headers()[header::LOCATION], "/");
}

#[tokio::test]
async fn forgot_password_does_not_enumerate() {
    let h = harness().await;
    let u = h.store.add_user("alice", "old-password-1", Role::Member);

    let known = body(request_reset(&h, &u.email.unwrap()).await).await;
    assert_eq!(h.sent().len(), 1);
    let unknown = body(request_reset(&h, "nobody@example.test").await).await;
    assert_eq!(h.sent().len(), 1, "no mail for unknown address");
    assert_eq!(known, unknown);
    let blank = body(request_reset(&h, "").await).await;
    assert_eq!(known, blank);
    // A username is not an email.
    let by_name = body(request_reset(&h, "alice").await).await;
    assert_eq!(known, by_name);
    assert_eq!(h.sent().len(), 1);
}

#[tokio::test]
async fn expired_and_bogus_tokens_are_rejected() {
    let h = harness().await;
    let u = h.store.add_user("alice", "old-password-1", Role::Member);
    let secret = format!("{}.expired-secret", u.tenant_id.0);
    h.state
        .tokens
        .issue_token(&NewAuthToken {
            user_id: u.id,
            purpose: TokenPurpose::ResetPassword,
            token_hash: hash_token(&secret),
            expires_at: Utc::now() - Duration::minutes(1),
        })
        .await
        .unwrap();
    let form = format!("token={secret}&password=brand-new-pass&confirm=brand-new-pass");
    let r = h.send(form_post("/reset-password", None, &form)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = h
        .send(form_post(
            "/reset-password",
            None,
            "token=garbage&password=brand-new-pass&confirm=brand-new-pass",
        ))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = h.send(get_req("/reset-password", None)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // Password unchanged.
    assert!(h.login("alice", "old-password-1").await.headers()[header::LOCATION] == "/");

    // A verify token cannot be used to reset.
    let vs = format!("{}.verify-secret", u.tenant_id.0);
    h.state
        .tokens
        .issue_token(&NewAuthToken {
            user_id: u.id,
            purpose: TokenPurpose::VerifyEmail,
            token_hash: hash_token(&vs),
            expires_at: Utc::now() + Duration::hours(1),
        })
        .await
        .unwrap();
    let r = h
        .send(form_post(
            "/reset-password",
            None,
            &format!("token={vs}&password=brand-new-pass&confirm=brand-new-pass"),
        ))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

async fn unverified(h: &H) -> User {
    h.store.add_user("bob", "bob-password-1", Role::Member)
}

#[tokio::test]
async fn verify_flow() {
    let h = harness().await;
    let u = unverified(&h).await;
    assert!(u.email_verified_at.is_none());
    send_verification(&h.state, &u, &format!("{BASE}/"))
        .await
        .unwrap();
    let sent = h.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, u.email.clone().unwrap());
    let path = path_of(&link_in(&sent[0].text, "/verify-email"));
    assert!(path.starts_with("/verify-email?token="));

    let r = h.send(get_req(&path, None)).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(body(r).await.contains("confirmed"));
    let ctx = qr_core::TenantContext {
        tenant_id: u.tenant_id,
        actor: u.id,
        role: Role::Super,
    };
    let after = h.state.users.get(&ctx, u.id).await.unwrap().unwrap();
    assert!(after.email_verified_at.is_some());

    // Second use fails.
    let r = h.send(get_req(&path, None)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn resend_verification_requires_csrf_and_login() {
    let h = harness().await;
    let u = unverified(&h).await;

    // Not logged in: redirected, nothing sent.
    let r = h.send(form_post("/resend-verification", None, "")).await;
    assert!(r.status().is_redirection() || r.status() == StatusCode::UNAUTHORIZED);
    assert!(h.sent().is_empty());

    let r = h.login("bob", "bob-password-1").await;
    let cookie = session_cookie(&r);

    // Missing CSRF: forbidden.
    let r = h
        .send(form_post("/resend-verification", Some(&cookie), ""))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(h.sent().is_empty());

    // Fetch the CSRF token from the stored session.
    let csrf = h.store.first_session_csrf().expect("csrf");
    let r = h
        .send(form_post(
            "/resend-verification",
            Some(&cookie),
            &format!("csrf_token={csrf}"),
        ))
        .await;
    assert!(r.status().is_redirection(), "got {}", r.status());
    assert_eq!(h.sent().len(), 1);

    // Once verified, nothing more is sent.
    h.state
        .users
        .set_email_verified(u.id, Utc::now())
        .await
        .unwrap();
    let r = h
        .send(form_post(
            "/resend-verification",
            Some(&cookie),
            &format!("csrf_token={csrf}"),
        ))
        .await;
    assert!(r.status().is_redirection());
    assert_eq!(h.sent().len(), 1);
}

#[tokio::test]
async fn ce_without_mailer_has_no_routes() {
    let h = harness_with(AuthModule::default(), false).await;
    h.store.add_user("alice", "old-password-1", Role::Member);
    for uri in [
        "/forgot-password",
        "/reset-password?token=x",
        "/verify-email?token=x",
    ] {
        let r = h.send(get_req(uri, None)).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "GET {uri}");
    }
    for uri in ["/forgot-password", "/reset-password"] {
        let r = h.send(form_post(uri, None, "email=a%40b.c&token=x")).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "POST {uri}");
    }
    let r = h.login("alice", "old-password-1").await;
    let cookie = session_cookie(&r);
    let csrf = h.store.first_session_csrf().unwrap();
    let r = h
        .send(form_post(
            "/resend-verification",
            Some(&cookie),
            &format!("csrf_token={csrf}"),
        ))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let r = h.send(get_req("/login", None)).await;
    assert!(!body(r).await.contains("forgot-password"));
}

#[tokio::test]
async fn login_page_links_forgot_password_only_with_mailer() {
    let h = harness().await;
    let r = h.send(get_req("/login", None)).await;
    assert!(body(r).await.contains("/forgot-password"));
}

#[tokio::test]
async fn forgot_password_is_throttled_per_ip() {
    let h = harness_with(
        AuthModule::default()
            .with_mail_throttle(LoginThrottle::new(2, std::time::Duration::from_secs(60))),
        true,
    )
    .await;
    let u = h.store.add_user("alice", "old-password-1", Role::Member);
    let email = u.email.unwrap();
    assert_eq!(request_reset(&h, &email).await.status(), StatusCode::OK);
    assert_eq!(request_reset(&h, &email).await.status(), StatusCode::OK);
    assert_eq!(
        request_reset(&h, &email).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(h.sent().len(), 2);
}

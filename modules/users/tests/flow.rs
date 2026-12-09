//! Users module against the in-memory fakes, through the real composer
//! and the real auth module login flow.

use axum::body::Body;
use axum::http::{header, Request, Response};
use axum::Router;
use http_body_util::BodyExt;
use qr_core::Role;
use qr_mod_auth::AuthModule;
use qr_mod_users::UsersModule;
use qr_web::testing::{app_state, FakeStore};
use qr_web::{build, Config, Module};
use std::sync::Arc;
use tower::ServiceExt;

struct H {
    app: Router,
    store: Arc<FakeStore>,
}

async fn harness() -> H {
    let (state, store) = app_state(Config::default());
    let modules: Vec<Box<dyn Module>> =
        vec![Box::new(AuthModule::default()), Box::new(UsersModule)];
    H {
        app: build(modules, state).await,
        store,
    }
}

async fn body(r: Response<Body>) -> String {
    String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

fn cookies(r: &Response<Body>) -> String {
    r.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            let first = v.to_str().ok()?.split(';').next()?.to_owned();
            let (_, val) = first.split_once('=')?;
            (!val.is_empty()).then_some(first)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

async fn send(h: &H, req: Request<Body>) -> Response<Body> {
    h.app.clone().oneshot(req).await.unwrap()
}

fn get(uri: &str, cookie: &str) -> Request<Body> {
    Request::get(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap()
}

fn post(uri: &str, cookie: &str, form: &str) -> Request<Body> {
    Request::post(uri)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .unwrap()
}

/// Log in; returns (cookie header, csrf token).
async fn login(h: &H, user: &str, pass: &str) -> (String, String) {
    let r = send(
        h,
        Request::post("/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!("username={user}&password={pass}")))
            .unwrap(),
    )
    .await;
    assert!(r.status().is_redirection());
    let cookie = cookies(&r);
    assert!(cookie.contains("qr_session="), "login failed for {user}");
    let r = send(h, get("/users", &cookie)).await;
    let html = body(r).await;
    let m = "name=\"csrf-token\" content=\"";
    let s = html.find(m).map(|i| i + m.len());
    let csrf = s
        .map(|s| html[s..s + html[s..].find('"').unwrap()].to_owned())
        .unwrap_or_default();
    (cookie, csrf)
}

fn location(r: &Response<Body>) -> String {
    r.headers()[header::LOCATION].to_str().unwrap().to_owned()
}

#[tokio::test]
async fn member_and_admin_are_forbidden_super_is_not() {
    let h = harness().await;
    h.store.add_user("root", "rootpassword", Role::Super);
    h.store.add_user("mem", "mempassword", Role::Member);
    h.store.add_user("adm", "admpassword", Role::Admin);
    for (u, p) in [("mem", "mempassword"), ("adm", "admpassword")] {
        let (c, _) = login(&h, u, p).await;
        for uri in ["/users", "/user", "/user?edit=true&id=1"] {
            assert_eq!(send(&h, get(uri, &c)).await.status(), 403, "{u} {uri}");
        }
    }
    let (c, _) = login(&h, "root", "rootpassword").await;
    let r = send(&h, get("/users", &c)).await;
    assert_eq!(r.status(), 200);
    let b = body(r).await;
    assert!(b.contains("Add new") && b.contains("root"));
}

#[tokio::test]
async fn create_edit_delete_lifecycle_and_session_revocation() {
    let h = harness().await;
    let root = h.store.add_user("root", "rootpassword", Role::Super);
    let (c, csrf) = login(&h, "root", "rootpassword").await;

    // Missing CSRF -> 403.
    let r = send(
        &h,
        post("/user", &c, "username=x&password=longenough1&role=member"),
    )
    .await;
    assert_eq!(r.status(), 403);

    let form = |extra: &str| format!("csrf_token={csrf}&{extra}");
    // Validation failures flash and redirect back to the form.
    for bad in [
        "username=a%40b&password=longenough1&role=member",
        "username=ok&password=short&role=member",
        "username=ok&password=longenough1&role=wizard",
        "username=ok&email=nope&password=longenough1&role=member",
    ] {
        let r = send(&h, post("/user", &c, &form(bad))).await;
        assert_eq!(location(&r), "/user", "{bad}");
    }
    assert_eq!(h.store.user_count(), 1);

    let r = send(
        &h,
        post(
            "/user",
            &c,
            &form("username=bob&email=bob%40example.com&password=bobpassword&role=member"),
        ),
    )
    .await;
    assert_eq!(location(&r), "/users");
    assert_eq!(h.store.user_count(), 2);

    // Duplicate -> back to the form with a failure flash.
    let r = send(
        &h,
        post(
            "/user",
            &c,
            &form("username=BOB&password=bobpassword2&role=member"),
        ),
    )
    .await;
    assert_eq!(location(&r), "/user");

    // bob can log in with the email too, then holds a session.
    let (bc, _) = login(&h, "bob%40example.com", "bobpassword").await;
    assert_eq!(send(&h, get("/users", &bc)).await.status(), 403); // authed => 403
    let sessions_before = h.store.session_count();

    // Password change revokes bob's sessions (blank password would keep it).
    let bob_id = 2;
    let r = send(
        &h,
        post(
            "/user",
            &c,
            &form(&format!(
                "edit=true&id={bob_id}&username=bob&email=&password=&role=member"
            )),
        ),
    )
    .await;
    assert_eq!(location(&r), "/users");
    assert_eq!(
        h.store.session_count(),
        sessions_before,
        "blank pw keeps sessions"
    );
    let r = send(
        &h,
        post(
            "/user",
            &c,
            &form(&format!(
                "edit=true&id={bob_id}&username=bob&password=newbobpassword&role=admin"
            )),
        ),
    )
    .await;
    assert_eq!(location(&r), "/users");
    assert_eq!(h.store.session_count(), sessions_before - 1);
    assert!(send(&h, get("/users", &bc)).await.status().is_redirection());
    login(&h, "bob", "newbobpassword").await;

    // Edit form renders prefilled; unknown id is 404.
    let r = send(&h, get("/user?edit=true&id=2", &c)).await;
    assert_eq!(r.status(), 200);
    assert!(body(r).await.contains(r#"value="bob""#));
    assert_eq!(
        send(&h, get("/user?edit=true&id=999", &c)).await.status(),
        404
    );

    // Cannot delete yourself; cannot demote the last super.
    let r = send(
        &h,
        post("/user/delete", &c, &form(&format!("del_id={}", root.id))),
    )
    .await;
    assert_eq!(location(&r), "/users");
    assert_eq!(h.store.user_count(), 2);
    let r = send(
        &h,
        post(
            "/user",
            &c,
            &form(&format!(
                "edit=true&id={}&username=root&password=&role=admin",
                root.id
            )),
        ),
    )
    .await;
    assert!(location(&r).starts_with("/user?edit=true"));

    // Delete bob: gone, sessions revoked.
    let (bc, _) = login(&h, "bob", "newbobpassword").await;
    let r = send(&h, post("/user/delete", &c, &form("del_id=2"))).await;
    assert_eq!(location(&r), "/users");
    assert_eq!(h.store.user_count(), 1);
    assert!(send(&h, get("/users", &bc)).await.status().is_redirection());
}

#[tokio::test]
async fn sort_and_search_params_have_safe_fallbacks() {
    let h = harness().await;
    h.store.add_user("root", "rootpassword", Role::Super);
    let (c, _) = login(&h, "root", "rootpassword").await;
    for q in [
        "sort=username;DROP&dir=sideways&page=abc",
        "sort=username&dir=desc&page=0",
        "search=%25&page=99999999999",
        "search=%3Cscript%3Ealert(1)%3C%2Fscript%3E",
    ] {
        let r = send(&h, get(&format!("/users?{q}"), &c)).await;
        assert_eq!(r.status(), 200, "{q}");
        assert!(!body(r).await.contains("<script>alert"));
    }
}

//! The real application (temp-dir SQLite, fs cache, all CE modules, the
//! real /login flow) driven in-process.

use axum::body::Body;
use axum::http::{header, Request, Response};
use axum::Router;
use http_body_util::BodyExt;
use qr_ce::{app_state, build_app, migrate, modules};
use qr_db_sqlite::SqliteBackend;
use qr_web::Config;
use tower::ServiceExt;

struct Env {
    app: Router,
    _dir: tempfile::TempDir,
}

async fn start() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("qrcode.db").display());
    let backend = SqliteBackend::connect(&url).await.unwrap();
    migrate(&backend, &modules()).await.unwrap();
    // Idempotent: a second run must not re-apply anything or fail.
    migrate(&backend, &modules()).await.unwrap();

    let config = Config {
        asset_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
        ..Config::default()
    };
    let cache = dir.path().join("cache");
    let state = app_state(config.clone(), backend.clone(), &cache);
    qr_mod_auth::seed_super_user(&state, "admin", "admin-password-1")
        .await
        .unwrap()
        .expect("seeded");
    Env {
        app: build_app(config, backend, cache).await,
        _dir: dir,
    }
}

async fn send(e: &Env, req: Request<Body>) -> Response<Body> {
    e.app.clone().oneshot(req).await.unwrap()
}

async fn text(r: Response<Body>) -> String {
    String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).into_owned()
}

fn get(uri: &str, cookie: &str) -> Request<Body> {
    let mut b = Request::get(uri);
    if !cookie.is_empty() {
        b = b.header(header::COOKIE, cookie);
    }
    b.body(Body::empty()).unwrap()
}

fn post(uri: &str, cookie: &str, form: &str) -> Request<Body> {
    let mut b =
        Request::post(uri).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if !cookie.is_empty() {
        b = b.header(header::COOKIE, cookie);
    }
    b.body(Body::from(form.to_owned())).unwrap()
}

fn cookie_header(r: &Response<Body>) -> String {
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

fn csrf_of(html: &str) -> String {
    let m = "name=\"csrf-token\" content=\"";
    let s = html.find(m).expect("csrf meta tag") + m.len();
    html[s..s + html[s..].find('"').unwrap()].to_owned()
}

/// Real /login flow. Returns (cookie header, csrf token).
async fn login(e: &Env, user: &str, pass: &str) -> (String, String) {
    let r = send(
        e,
        post("/login", "", &format!("username={user}&password={pass}")),
    )
    .await;
    assert_eq!(r.status(), 303, "login should redirect");
    assert_eq!(r.headers()[header::LOCATION], "/");
    let cookie = cookie_header(&r);
    assert!(cookie.contains("qr_session="));
    let r = send(e, get("/", &cookie)).await;
    assert_eq!(r.status(), 200);
    let csrf = csrf_of(&text(r).await);
    (cookie, csrf)
}

#[tokio::test]
async fn healthz_login_page_assets() {
    let e = start().await;
    let r = send(&e, get("/healthz", "")).await;
    assert_eq!(r.status(), 200);

    let r = send(&e, get("/login", "")).await;
    assert_eq!(r.status(), 200);
    let b = text(r).await;
    assert!(b.contains("<form") && b.contains("password"));

    for (path, needle) in [
        ("/dist/css/adminlte.min.css", "AdminLTE"),
        ("/dist/js/htmx.min.js", "htmx"),
        ("/plugins/chart.js/Chart.min.js", "Chart.js"),
        ("/plugins/jquery/jquery.min.js", "jQuery"),
    ] {
        let r = send(&e, get(path, "")).await;
        assert_eq!(r.status(), 200, "{path}");
        assert!(text(r).await.contains(needle), "{path}");
    }
}

#[tokio::test]
async fn unauthenticated_dashboard_redirects_without_markup() {
    let e = start().await;
    let r = send(&e, get("/", "")).await;
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()[header::LOCATION], "/login");
    let b = text(r).await;
    assert!(
        !b.contains("Total qr codes") && !b.contains("info-box"),
        "{b}"
    );
    // Same for the Super-only pages.
    for p in ["/users", "/user"] {
        assert_eq!(send(&e, get(p, "")).await.status(), 303, "{p}");
    }
}

#[tokio::test]
async fn full_flow_super_creates_member_who_is_limited() {
    let e = start().await;
    let (sc, csrf) = login(&e, "admin", "admin-password-1").await;

    // Dashboard renders with totals, charts, nav.
    let b = text(send(&e, get("/", &sc)).await).await;
    for needle in [
        "Total qr codes",
        "Dynamic Qr codes",
        "Static QR codes",
        "Total Scans",
        r#"id="created-chart""#,
        r#"id="scan-chart""#,
        r#"id="dashboard-data""#,
        r#"href="/users""#,
    ] {
        assert!(b.contains(needle), "dashboard missing {needle}");
    }

    // CSRF-less POST is rejected, before and after the user exists.
    let r = send(
        &e,
        post(
            "/user",
            &sc,
            "username=eve&password=password123&role=member",
        ),
    )
    .await;
    assert_eq!(r.status(), 403);
    assert_eq!(
        send(&e, post("/user/delete", &sc, "del_id=1"))
            .await
            .status(),
        403
    );

    // Create a member through the real form.
    let r = send(
        &e,
        post(
            "/user",
            &sc,
            &format!("csrf_token={csrf}&username=mia&email=mia%40example.com&password=mia-password-1&role=member"),
        ),
    )
    .await;
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()[header::LOCATION], "/users");
    let b = text(send(&e, get("/users", &sc)).await).await;
    assert!(b.contains("mia") && b.contains("mia@example.com") && b.contains("Member"));

    // The member logs in (by email), sees the dashboard, but not Users.
    let (mc, _) = login(&e, "mia%40example.com", "mia-password-1").await;
    let b = text(send(&e, get("/", &mc)).await).await;
    assert!(b.contains("Total qr codes"));
    assert!(
        !b.contains(r#"href="/users""#),
        "Users nav hidden for members"
    );
    for p in ["/users", "/user"] {
        assert_eq!(send(&e, get(p, &mc)).await.status(), 403, "{p}");
    }

    // Deleting the member (with CSRF) kills their session.
    let r = send(
        &e,
        post("/user/delete", &sc, &format!("csrf_token={csrf}&del_id=2")),
    )
    .await;
    assert_eq!(r.status(), 303);
    assert_eq!(send(&e, get("/", &mc)).await.status(), 303);
}

#[tokio::test]
async fn legacy_php_urls_redirect_into_the_real_app() {
    let e = start().await;

    // An old bookmark is permanently redirected, query intact...
    let r = send(&e, get("/users.php?search_str=bob&page=2", "")).await;
    assert_eq!(r.status(), 308);
    assert_eq!(
        r.headers()[header::LOCATION],
        "/users?search_str=bob&page=2"
    );

    // ...and the destination still enforces authentication: an old link is
    // not a way around the login (and leaks no page content).
    let r = send(&e, get("/users", "")).await;
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()[header::LOCATION], "/login");
    assert!(!text(r).await.contains("Users"));

    // Logged in, the old edit link lands on the real edit page.
    let (cookie, _csrf) = login(&e, "admin", "admin-password-1").await;
    let loc = send(&e, get("/user.php?edit=true&id=1", &cookie)).await;
    assert_eq!(loc.status(), 308);
    let target = loc.headers()[header::LOCATION].to_str().unwrap().to_owned();
    assert_eq!(target, "/user?edit=true&id=1");
    let page = send(&e, get(&target, &cookie)).await;
    assert_eq!(page.status(), 200);

    // The dashboard, list pages and the static-type picker map too.
    for (old, new) in [
        ("/index.php", "/"),
        ("/dynamic_qrcodes.php", "/dynamic_qrcodes"),
        ("/static_qrcodes.php", "/static_qrcodes"),
        ("/static_qrcode.php?type=wifi", "/static_qrcode/new/wifi"),
    ] {
        let r = send(&e, get(old, &cookie)).await;
        assert_eq!(r.status(), 308, "{old}");
        assert_eq!(r.headers()[header::LOCATION], new, "{old}");
        let dest = send(&e, get(new, &cookie)).await;
        assert_eq!(dest.status(), 200, "{new} should render");
    }

    // read.php is a real resolver route, never a redirect: an unknown
    // identifier is a 404, not a 308.
    let r = send(&e, get("/read.php?id=ZZZZZZZZZZ", "")).await;
    assert_eq!(r.status(), 404);
}

/// Regression: with no usable ASSET_DIR (wrong cwd, bare binary) the
/// compiled-in assets must still be served with real content types.
/// Previously every asset 404'd with no Content-Type, which `nosniff`
/// made browsers report as corrupted content.
#[tokio::test]
async fn assets_are_served_from_the_binary_when_asset_dir_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("qrcode.db").display());
    let backend = SqliteBackend::connect(&url).await.unwrap();
    migrate(&backend, &modules()).await.unwrap();
    let config = Config {
        asset_dir: dir.path().join("does-not-exist"),
        embedded_assets: Some(qr_ce::assets::lookup),
        ..Config::default()
    };
    let app = build_app(config, backend, dir.path().join("cache")).await;
    for (path, ct) in [
        ("/dist/css/adminlte.min.css", "text/css"),
        ("/dist/js/htmx.min.js", "text/javascript"),
        ("/plugins/jquery/jquery.min.js", "text/javascript"),
        ("/dist/img/Symbol_WhiteBlue.png", "image/png"),
    ] {
        let r = app.clone().oneshot(get(path, "")).await.unwrap();
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(r.headers()[header::CONTENT_TYPE], ct, "{path}");
    }
    for p in ["/dist/nope.css", "/dist/../Cargo.toml", "/dist/"] {
        let r = app.clone().oneshot(get(p, "")).await.unwrap();
        assert_eq!(r.status(), 404, "{p}");
    }
}

/// PHP parity: sidebar groups "Dynamic/Static Qr codes" as collapsible trees
/// (List all / Add new); the group holding the current page is open.
#[tokio::test]
async fn sidebar_groups_are_trees_and_open_on_their_pages() {
    let e = start().await;
    let (cookie, _) = login(&e, "admin", "admin-password-1").await;
    let home = text(send(&e, get("/", &cookie)).await).await;
    assert_eq!(home.matches("has-treeview").count(), 2, "{home}");
    // AdminLTE only wires expand/collapse on this widget hook.
    assert!(home.contains("data-widget=\"treeview\""));
    assert!(!home.contains("menu-open"));
    for t in ["Dynamic Qr codes", "Static Qr codes", "List all", "Add new"] {
        assert!(home.contains(t), "{t}");
    }
    let page = text(send(&e, get("/dynamic_qrcodes", &cookie)).await).await;
    assert_eq!(page.matches("menu-open").count(), 1);
    let at = page.find("menu-open").unwrap();
    assert!(page[at..].contains("Dynamic Qr codes"));
    let page = text(send(&e, get("/static_qrcode", &cookie)).await).await;
    let at = page.find("menu-open").unwrap();
    assert!(page[at..at + 400].contains("Static Qr codes"));
}

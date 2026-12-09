//! The reference module composed for real (login, CSRF, nav, migrations)
//! plus every way a composition can be rejected.

use axum::body::Body;
use axum::http::{header, Request, Response};
use http_body_util::BodyExt;
use qr_core::Role;
use qr_mod_auth::AuthModule;
use qr_mod_hello::{Greeter, HelloModule};
use qr_web::testing::app_state;
use qr_web::{build, validate, Backend, ComposeError, Config, Extensions, MigrationRunner, Module};
use std::sync::Arc;
use tower::ServiceExt;

fn mods() -> Vec<Box<dyn Module>> {
    vec![Box::new(AuthModule::default()), Box::new(HelloModule)]
}

fn with_greeter(state: qr_web::AppState) -> qr_web::AppState {
    qr_web::AppState {
        ext: Extensions::new().with(Arc::new(Greeter {
            greeting: "Howdy".into(),
        })),
        ..state
    }
}

async fn text(r: Response<Body>) -> String {
    String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).into_owned()
}

fn cookie_of(r: &Response<Body>) -> String {
    r.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| {
            let f = v.to_str().ok()?.split(';').next()?.to_owned();
            let (k, val) = f.split_once('=')?;
            (!val.is_empty() && k != "flash").then_some(f)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn csrf_of(html: &str) -> String {
    let m = "name=\"csrf-token\" content=\"";
    let s = html.find(m).unwrap() + m.len();
    html[s..s + html[s..].find('"').unwrap()].to_owned()
}

#[tokio::test]
async fn composed_module_works_end_to_end() {
    let (state, store) = app_state(Config::default());
    store.add_user("root", "root-pass-1", Role::Super);
    let app = build(mods(), with_greeter(state)).await;
    let send = |req: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(req).await.unwrap() }
    };

    // public route: no login needed; protected route: bounced to /login.
    assert_eq!(
        text(send(Request::get("/hello/ping").body(Body::empty()).unwrap()).await).await,
        "pong"
    );
    let r = send(Request::get("/hello").body(Body::empty()).unwrap()).await;
    assert_eq!(r.headers()[header::LOCATION], "/login");

    let r = send(
        Request::post("/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("username=root&password=root-pass-1"))
            .unwrap(),
    )
    .await;
    let cookie = cookie_of(&r);
    let page = text(
        send(
            Request::get("/hello")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await,
    )
    .await;
    // Ext<Greeter> + PageContext + grouped nav entry all present.
    assert!(page.contains("Howdy, root!"), "{page}");
    assert!(page.contains("Say hello") && page.contains("has-treeview"));

    // POST needs the CSRF token.
    let post = |body: String| {
        Request::post("/hello")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &cookie)
            .body(Body::from(body))
            .unwrap()
    };
    assert_eq!(send(post("who=Ann".into())).await.status(), 403);
    let r = send(post(format!("who=Ann&csrf_token={}", csrf_of(&page)))).await;
    assert!(r.status().is_redirection());
}

#[tokio::test]
async fn nav_entry_is_hidden_below_its_required_role() {
    let (state, store) = app_state(Config::default());
    store.add_user("mia", "member-pass-1", Role::Member);
    let app = build(mods(), with_greeter(state)).await;
    let r = app
        .clone()
        .oneshot(
            Request::post("/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=mia&password=member-pass-1"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = cookie_of(&r);
    let page = text(
        app.oneshot(
            Request::get("/hello")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap(),
    )
    .await;
    assert!(
        !page.contains("Say hello"),
        "Member must not see an Admin entry"
    );
}

#[test]
fn migrations_are_planned_per_backend_and_namespaced() {
    let ids = |b| {
        MigrationRunner::plan(&mods(), b)
            .unwrap()
            .iter()
            .map(|m| m.id())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(Backend::Sqlite), ["hello:0001_init"]);
    assert_eq!(ids(Backend::Postgres), ["hello:0001_init"]);
}

#[test]
fn bad_compositions_are_rejected_with_a_reason() {
    let (state, _) = app_state(Config::default());
    let ok = with_greeter(state.clone());

    assert_eq!(validate(&mods(), &ok), Ok(()));

    // startup_check: service not registered.
    assert!(matches!(
        validate(&mods(), &state),
        Err(ComposeError::StartupCheck {
            module: "hello",
            ..
        })
    ));
    // depends_on: missing entirely.
    let only_hello: Vec<Box<dyn Module>> = vec![Box::new(HelloModule)];
    assert_eq!(
        validate(&only_hello, &ok),
        Err(ComposeError::MissingDependency {
            module: "hello",
            dep: "auth"
        })
    );
    // depends_on: present but listed after.
    let wrong_order: Vec<Box<dyn Module>> =
        vec![Box::new(HelloModule), Box::new(AuthModule::default())];
    assert_eq!(
        validate(&wrong_order, &ok),
        Err(ComposeError::DependencyOrder {
            module: "hello",
            dep: "auth"
        })
    );
    // duplicate names.
    let dup: Vec<Box<dyn Module>> = vec![
        Box::new(AuthModule::default()),
        Box::new(AuthModule::default()),
    ];
    assert_eq!(validate(&dup, &ok), Err(ComposeError::Duplicate("auth")));
}

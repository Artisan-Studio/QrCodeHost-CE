//! End-to-end tests: real SQLite + QrCodeRenderer + FsArtifactStorage in a
//! tempdir, driven through the router from `qr_web::build` with the real
//! `/login` flow.

use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use qr_core::*;
use qr_db_sqlite::SqliteBackend;
use qr_mod_auth::{seed_super_user, AuthModule};
use qr_mod_qrcodes::QrcodesModule;
use qr_render::QrCodeRenderer;
use qr_storage_fs::FsArtifactStorage;
use qr_web::{build, hash_password, AppState, Config, Module};
use std::io::Read;
use std::sync::Arc;
use tower::ServiceExt;

const BASE: &str = "https://qr.example.test";

/// Switchable entitlements so tests can play a lapsed / dynamic-less plan.
struct TestEnt(std::sync::Mutex<Entitlements>);
#[axum::async_trait]
impl EntitlementsProvider for TestEnt {
    async fn for_tenant(&self, _: TenantId) -> qr_core::Result<Entitlements> {
        Ok(*self.0.lock().unwrap())
    }
}

struct H {
    app: Router,
    ent: Arc<TestEnt>,
    state: AppState,
    super_ctx: TenantContext,
    _dir: tempfile::TempDir,
}

async fn harness() -> H {
    harness_with(None).await
}

/// `manage_domains_url`: what a hosted edition sets for the "Manage domains"
/// link on the new-code form (`None` in CE).
async fn harness_with(manage_domains_url: Option<&str>) -> H {
    let dir = tempfile::tempdir().unwrap();
    let ent = Arc::new(TestEnt(std::sync::Mutex::new(Entitlements::ALL)));
    let db = Arc::new(SqliteBackend::connect_in_memory().await.unwrap());
    let config = Config {
        base_url: BASE.into(),
        manage_domains_url: manage_domains_url.map(str::to_owned),
        ..Config::default()
    };
    let state = AppState {
        tenants: db.clone(),
        users: db.clone(),
        sessions: db.clone(),
        remember: db.clone(),
        tokens: db.clone(),
        qrcodes: db.clone(),
        resolver: db.clone(),
        domains: db.clone(),
        renderer: Arc::new(QrCodeRenderer::new()),
        artifacts: Arc::new(FsArtifactStorage::new(dir.path().join("cache"))),
        config: Arc::new(config),
        entitlements: ent.clone(),
        mailer: None,
        geo: None,
        ext: Default::default(),
    };
    let su = seed_super_user(&state, "root", "root-pass-1")
        .await
        .unwrap()
        .unwrap();
    let modules: Vec<Box<dyn Module>> =
        vec![Box::new(AuthModule::default()), Box::new(QrcodesModule)];
    let app = build(modules, state.clone()).await;
    H {
        app,
        ent,
        super_ctx: TenantContext {
            tenant_id: su.tenant_id,
            actor: su.id,
            role: Role::Super,
        },
        state,
        _dir: dir,
    }
}

impl H {
    async fn add_member(&self, name: &str, pass: &str) -> User {
        self.state
            .users
            .create(
                &self.super_ctx,
                NewUser {
                    username: name.into(),
                    email: None,
                    password_hash: hash_password(pass).unwrap(),
                    role: Role::Member,
                },
            )
            .await
            .unwrap()
    }

    async fn login(&self, user: &str, pass: &str) -> Client {
        let r = self
            .app
            .clone()
            .oneshot(
                Request::post("/login")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("username={user}&password={pass}")))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(r.status().is_redirection(), "login failed: {}", r.status());
        let cookie = r
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| {
                let first = v.to_str().ok()?.split(';').next()?.to_owned();
                let (k, val) = first.split_once('=')?;
                (!val.is_empty() && k != "flash").then_some(first)
            })
            .collect::<Vec<_>>()
            .join("; ");
        let mut c = Client {
            app: self.app.clone(),
            cookie,
            csrf: String::new(),
        };
        let page = body_string(c.get("/dynamic_qrcode").await).await;
        let m = "name=\"csrf-token\" content=\"";
        let s = page.find(m).expect("csrf meta") + m.len();
        c.csrf = page[s..s + page[s..].find('"').unwrap()].to_owned();
        c
    }

    async fn dynamics(&self) -> Vec<Qrcode> {
        self.list(KindFilter::Dynamic).await
    }
    async fn statics(&self) -> Vec<Qrcode> {
        self.list(KindFilter::Static).await
    }
    async fn list(&self, kind: KindFilter) -> Vec<Qrcode> {
        self.state
            .qrcodes
            .list(
                &self.super_ctx,
                &QrListQuery {
                    kind,
                    search: None,
                    sort_by: QrSortBy::Id,
                    sort_dir: SortDir::Asc,
                    page: Pagination {
                        page: 1,
                        per_page: 100,
                    },
                },
            )
            .await
            .unwrap()
            .items
    }

    /// Public request (no cookies).
    async fn public(&self, uri: &str) -> Response<Body> {
        self.app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header(header::HOST, "qr.example.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }
}

struct Client {
    app: Router,
    cookie: String,
    csrf: String,
}

impl Client {
    async fn get(&self, uri: &str) -> Response<Body> {
        self.app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header(header::COOKIE, &self.cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }
    /// POST with the CSRF token appended to the form body.
    async fn post(&self, uri: &str, form: &str) -> Response<Body> {
        self.post_raw(uri, &format!("{form}&csrf_token={}", self.csrf))
            .await
    }
    async fn post_raw(&self, uri: &str, form: &str) -> Response<Body> {
        self.app
            .clone()
            .oneshot(
                Request::post(uri)
                    .header(header::COOKIE, &self.cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(form.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }
}

async fn body_bytes(r: Response<Body>) -> Vec<u8> {
    r.into_body().collect().await.unwrap().to_bytes().to_vec()
}
async fn body_string(r: Response<Body>) -> String {
    String::from_utf8(body_bytes(r).await).unwrap()
}

fn enc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

const OPTS: &str = "foreground=%23000000&background=%23ffffff&level=M&size=600&format=png";

fn dynamic_form(label: &str, link: &str) -> String {
    format!(
        "label={}&link={}&state=enable&{OPTS}",
        enc(label),
        enc(link)
    )
}

fn decode_qr(png: &[u8]) -> String {
    let img = image::load_from_memory(png).unwrap().to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(img);
    let grids = prepared.detect_grids();
    assert_eq!(grids.len(), 1, "expected exactly one QR code in the image");
    let (_meta, content) = grids[0].decode().expect("decodes");
    content
}

fn location(r: &Response<Body>) -> String {
    r.headers()[header::LOCATION].to_str().unwrap().to_owned()
}

// --------------------------------------------------------------------------

#[tokio::test]
async fn dynamic_lifecycle_create_image_edit_resolve() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;

    // Create via the form; the owner picker may be left out (-> self).
    let r = c
        .post(
            "/dynamic_qrcode",
            &dynamic_form("Shop door", "https://example.com/a"),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/dynamic_qrcodes");

    let all = h.dynamics().await;
    assert_eq!(all.len(), 1);
    let code = &all[0];
    let QrKind::Dynamic(d) = &code.kind else {
        panic!()
    };
    let ident = d.identifier.0.clone();
    assert_eq!(d.state, QrState::Enabled);

    // Appears in the list (label, identifier, thumbnail) — escaped.
    let list = body_string(c.get("/dynamic_qrcodes").await).await;
    assert!(list.contains("Shop door") && list.contains(&ident));
    assert!(list.contains(&format!("/qrcodes/{}/image", code.id)));

    // Image: a PNG that decodes to the resolver URL.
    let img = c.get(&format!("/qrcodes/{}/image", code.id)).await;
    assert_eq!(img.status(), StatusCode::OK);
    assert_eq!(img.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(img.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let png1 = body_bytes(img).await;
    assert_eq!(decode_qr(&png1), format!("{BASE}/r/{ident}"));

    // Edit target + label + state: identifier and image are unchanged.
    let r = c
        .post(
            &format!("/dynamic_qrcode/{}", code.id),
            &dynamic_form("Renamed", "https://example.org/b?x=1"),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let after = h.dynamics().await.remove(0);
    let QrKind::Dynamic(d2) = &after.kind else {
        panic!()
    };
    assert_eq!(d2.identifier.0, ident);
    assert_eq!(d2.target.as_str(), "https://example.org/b?x=1");
    assert_eq!(after.label, "Renamed");
    let png2 = body_bytes(c.get(&format!("/qrcodes/{}/image", code.id)).await).await;
    assert_eq!(png1, png2, "editing the target must not change the image");

    // Edit page renders with the current values.
    let page = body_string(
        c.get(&format!("/dynamic_qrcode?edit=true&id={}", code.id))
            .await,
    )
    .await;
    assert!(page.contains("https://example.org/b?x=1") && page.contains(&ident));

    // Resolver: 302 + headers, scan counted.
    let r = h.public(&format!("/r/{ident}")).await;
    assert_eq!(r.status(), StatusCode::FOUND);
    assert_eq!(location(&r), "https://example.org/b?x=1");
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(r.headers()[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(scan_count(&h, code.id).await, 1);

    // Legacy PHP URL keeps working and counts too.
    let r = h.public(&format!("/read.php?id={ident}")).await;
    assert_eq!(r.status(), StatusCode::FOUND);
    assert_eq!(location(&r), "https://example.org/b?x=1");
    assert_eq!(scan_count(&h, code.id).await, 2);

    // Disable: no redirect, no scan.
    let form = dynamic_form("Renamed", "https://example.org/b?x=1")
        .replace("state=enable", "state=disable");
    c.post(&format!("/dynamic_qrcode/{}", code.id), &form).await;
    for uri in [format!("/r/{ident}"), format!("/read.php?id={ident}")] {
        let r = h.public(&uri).await;
        assert_eq!(r.status(), StatusCode::GONE);
        assert!(r.headers().get(header::LOCATION).is_none());
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    }
    assert_eq!(scan_count(&h, code.id).await, 2);

    // Same image still (state change).
    let png3 = body_bytes(c.get(&format!("/qrcodes/{}/image", code.id)).await).await;
    assert_eq!(png1, png3);

    // Delete.
    let r = c
        .post("/dynamic_qrcodes/delete", &format!("del_id={}", code.id))
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert!(h.dynamics().await.is_empty());
    assert_eq!(
        h.public(&format!("/r/{ident}")).await.status(),
        StatusCode::NOT_FOUND
    );
}

async fn scan_count(h: &H, id: QrcodeId) -> u64 {
    let q = h
        .state
        .qrcodes
        .get(&h.super_ctx, id)
        .await
        .unwrap()
        .unwrap();
    match q.kind {
        QrKind::Dynamic(d) => d.scan_count,
        _ => panic!(),
    }
}

#[tokio::test]
async fn bad_links_are_rejected() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    for bad in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "ftp://example.com/x",
        "file:///etc/passwd",
        "//evil.example",
        "not a url",
        "",
    ] {
        let r = c.post("/dynamic_qrcode", &dynamic_form("x", bad)).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER, "{bad}");
        assert_eq!(
            location(&r),
            "/dynamic_qrcode",
            "bounced back to the form: {bad}"
        );
    }
    assert!(h.dynamics().await.is_empty());

    // Same rule on edit.
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("ok", "https://example.com"),
    )
    .await;
    let id = h.dynamics().await[0].id;
    let r = c
        .post(
            &format!("/dynamic_qrcode/{id}"),
            &dynamic_form("ok", "javascript:alert(1)"),
        )
        .await;
    assert!(location(&r).starts_with("/dynamic_qrcode?edit=true"));
    let QrKind::Dynamic(d) = h.dynamics().await.remove(0).kind else {
        panic!()
    };
    assert_eq!(d.target.as_str(), "https://example.com/");

    // Bad colour / size / format are rejected too.
    for opts in [
        "foreground=red&background=%23ffffff&level=L&size=300&format=png",
        "foreground=%23000000&background=%23ffffff&level=L&size=5000&format=png",
        "foreground=%23000000&background=%23ffffff&level=L&size=300&format=eps",
    ] {
        let r = c
            .post(
                "/dynamic_qrcode",
                &format!("label=x&link=https%3A%2F%2Fa.example&state=enable&{opts}"),
            )
            .await;
        assert_eq!(location(&r), "/dynamic_qrcode", "{opts}");
    }
    assert_eq!(h.dynamics().await.len(), 1);
}

#[tokio::test]
async fn static_types_create_and_decode_back() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;

    let cases: Vec<(&str, &str, &str)> = vec![
        ("text", "text=Hello%20%E2%98%83%20world", "Hello"),
        (
            "email",
            "email=a%40b.example&subject=Hi&message=Body+here",
            "MATMSG:TO:a@b.example",
        ),
        (
            "phone",
            "country_code=44&phone_number=7700900123",
            "TEL:447700900123",
        ),
        (
            "sms",
            "country_code=1&phone_number=5551234&message=hello",
            "SMSTO:15551234:hello",
        ),
        (
            "whatsapp",
            "country_code=39&phone_number=3331234567&message=ciao+mondo",
            "https://wa.me/393331234567",
        ),
        ("skype", "skype_username=live.bob", "skype:live.bob?call"),
        (
            "location",
            "latitude=40.7127753&longitude=-74.0059728",
            "GEO:40.7127753,-74.0059728;",
        ),
        (
            "vcard",
            "full_name=Ada+Lovelace&phone=%2B441234&email=ada%40example.org&company=Analytical",
            "BEGIN:VCARD",
        ),
        (
            "event",
            "title=Launch&start=2030-05-01+10%3A00&end=2030-05-01+11%3A00&timezone=Europe%2FRome",
            "BEGIN:VEVENT",
        ),
        (
            "bookmark",
            "url=https%3A%2F%2Fexample.com&title=Example",
            "MEBKM:TITLE:Example",
        ),
        (
            "wifi",
            "encryption=WPA&ssid=Home%3BNet&password=p%40ss%3Aword",
            r"WIFI:T:WPA;S:Home\;Net;",
        ),
        (
            "paypal",
            "payment_type=_click&email=shop%40example.com&item_name=Mug&amount=9.99&currency=EUR",
            "https://www.paypal.com/",
        ),
        (
            "bitcoin",
            "address=bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq&amount=0.01&label=Tip",
            "bitcoin:bc1qar0",
        ),
        (
            "2fa",
            "algorithms=totp&secret=JBSWY3DPEHPK3PXP&label=alice%40example.com&issuer=Example",
            "otpauth://totp/",
        ),
    ];
    assert_eq!(cases.len(), 14);

    for (slug, fields, _) in &cases {
        // The form page renders for each type.
        let page = c.get(&format!("/static_qrcode/new/{slug}")).await;
        assert_eq!(page.status(), StatusCode::OK, "{slug} form");
        let r = c
            .post(
                &format!("/static_qrcode/new/{slug}"),
                &format!("label=Static+{slug}&{fields}&{OPTS}"),
            )
            .await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER, "{slug}");
        assert_eq!(
            location(&r),
            "/static_qrcodes",
            "{slug} should have been created"
        );
    }
    let all = h.statics().await;
    assert_eq!(all.len(), 14);
    for (code, (slug, _, needle)) in all.iter().zip(&cases) {
        let QrKind::Static(content) = &code.kind else {
            panic!()
        };
        let payload = content.payload();
        assert!(payload.contains(needle), "{slug}: {payload}");
        let img = c.get(&format!("/qrcodes/{}/image", code.id)).await;
        assert_eq!(img.status(), StatusCode::OK, "{slug}");
        let decoded = decode_qr(&body_bytes(img).await);
        assert_eq!(&decoded, &payload, "{slug}");
    }

    // List + picker + edit pages render.
    let list = body_string(c.get("/static_qrcodes").await).await;
    assert!(list.contains("Static text"));
    let pick = body_string(c.get("/static_qrcode").await).await;
    for (slug, _, _) in &cases {
        assert!(pick.contains(&format!("/static_qrcode/new/{slug}")));
    }
    let edit = c
        .get(&format!("/static_qrcode?edit=true&id={}", all[0].id))
        .await;
    assert_eq!(edit.status(), StatusCode::OK);

    // Edit label/colour: payload unchanged, image re-rendered with new colours.
    let r = c
        .post(
            &format!("/static_qrcode/{}", all[0].id),
            "label=Relabelled&foreground=%23112233&background=%23ffffff&level=H&size=400&format=svg",
        )
        .await;
    assert_eq!(location(&r), "/static_qrcodes");
    let e = h.statics().await.remove(0);
    assert_eq!(e.label, "Relabelled");
    assert_eq!(e.render.format, ImageFormat::Svg);
    assert_eq!(e.kind, all[0].kind);

    // Validation errors bounce back to the form without creating anything.
    let before = h.statics().await.len();
    for (slug, fields) in [
        ("email", "email=not-an-email&message=x"),
        ("location", "latitude=999&longitude=0"),
        ("location", "latitude=abc&longitude=0"),
        ("wifi", "encryption=WPA&ssid="),
        (
            "event",
            "title=x&start=garbage&end=2030-01-01+10%3A00&timezone=Europe%2FRome",
        ),
        ("2fa", "algorithms=totp&secret=!!!&label=x"),
        ("phone", "country_code=44&phone_number=abc"),
    ] {
        let r = c
            .post(
                &format!("/static_qrcode/new/{slug}"),
                &format!("label=bad&{fields}&{OPTS}"),
            )
            .await;
        assert_eq!(
            location(&r),
            format!("/static_qrcode/new/{slug}"),
            "{slug}: {fields}"
        );
    }
    // Too much data for any QR code is rejected, not stored as a broken image.
    let huge = "x".repeat(8000);
    let r = c
        .post(
            "/static_qrcode/new/text",
            &format!("label=huge&text={huge}&{OPTS}"),
        )
        .await;
    assert_eq!(location(&r), "/static_qrcode/new/text");
    assert_eq!(h.statics().await.len(), before);

    // Unknown type => 404.
    assert_eq!(
        c.get("/static_qrcode/new/nope").await.status(),
        StatusCode::NOT_FOUND
    );

    // Delete.
    let r = c
        .post("/static_qrcodes/delete", &format!("del_id={}", all[1].id))
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(h.statics().await.len(), before - 1);
}

#[tokio::test]
async fn csrf_and_auth_are_enforced() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    c.post("/dynamic_qrcode", &dynamic_form("x", "https://example.com"))
        .await;
    let id = h.dynamics().await[0].id;

    // Mutations without / with a wrong token => 403, nothing changes.
    for (uri, form) in [
        (
            "/dynamic_qrcode".to_string(),
            dynamic_form("y", "https://example.com"),
        ),
        (
            format!("/dynamic_qrcode/{id}"),
            dynamic_form("y", "https://evil.example"),
        ),
        (
            "/dynamic_qrcodes/delete".to_string(),
            format!("del_id={id}"),
        ),
        (
            "/static_qrcode/new/text".to_string(),
            format!("label=a&text=b&{OPTS}"),
        ),
        (
            "/qrcodes/bulk".to_string(),
            format!("action=delete&type=dynamic&id={id}"),
        ),
    ] {
        let r = c.post_raw(&uri, &form).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{uri}");
        let r = c.post_raw(&uri, &format!("{form}&csrf_token=wrong")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    assert_eq!(h.dynamics().await.len(), 1);
    assert_eq!(h.dynamics().await[0].label, "x");

    // Unauthenticated: image and pages redirect to /login.
    for uri in [
        format!("/qrcodes/{id}/image"),
        "/dynamic_qrcodes".to_string(),
        "/static_qrcode".to_string(),
    ] {
        let r = h
            .app
            .clone()
            .oneshot(Request::get(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert!(r.status().is_redirection(), "{uri}");
        assert_eq!(location(&r), "/login");
    }
}

#[tokio::test]
async fn member_cannot_touch_other_users_codes() {
    let h = harness().await;
    let root = h.login("root", "root-pass-1").await;
    let bob_user = h.add_member("bob", "bob-pass-12").await;
    let bob = h.login("bob", "bob-pass-12").await;

    // root creates a dynamic code owned by root (explicit owner).
    root.post(
        "/dynamic_qrcode",
        &format!(
            "{}&id_owner={}",
            dynamic_form("root's", "https://example.com"),
            h.super_ctx.actor
        ),
    )
    .await;
    let rid = h.dynamics().await[0].id;
    let before = h.dynamics().await[0].clone();

    let img = bob.get(&format!("/qrcodes/{rid}/image")).await;
    assert_eq!(img.status(), StatusCode::NOT_FOUND);
    assert!(bob
        .get(&format!("/dynamic_qrcode?edit=true&id={rid}"))
        .await
        .status()
        .is_client_error());
    let r = bob
        .post(
            &format!("/dynamic_qrcode/{rid}"),
            &dynamic_form("hijack", "https://evil.example"),
        )
        .await;
    assert!(r.status().is_client_error(), "{}", r.status());
    let r = bob
        .post("/dynamic_qrcodes/delete", &format!("del_id={rid}"))
        .await;
    assert!(r.status().is_client_error(), "{}", r.status());
    let r = bob
        .post(
            "/qrcodes/bulk",
            &format!("action=delete&type=dynamic&id={rid}"),
        )
        .await;
    assert!(r.status().is_client_error(), "{}", r.status());
    let r = bob
        .post(
            "/qrcodes/bulk",
            &format!("action=download&type=dynamic&id={rid}"),
        )
        .await;
    assert!(r.status().is_client_error(), "{}", r.status());
    assert_eq!(h.dynamics().await[0], before, "untouched");

    // Bob's own code: owner is forced to bob even if he asks for someone else.
    let r = bob
        .post(
            "/dynamic_qrcode",
            &format!(
                "{}&id_owner={}",
                dynamic_form("bob's", "https://bob.example"),
                h.super_ctx.actor
            ),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let mine = h
        .dynamics()
        .await
        .into_iter()
        .find(|c| c.label == "bob's")
        .unwrap();
    assert_eq!(mine.owner_user_id, Some(bob_user.id));
    // Bob lists only his own.
    let list = body_string(bob.get("/dynamic_qrcodes").await).await;
    assert!(list.contains("bob&#39;s") || list.contains("bob's"));
    assert!(!list.contains("root&#39;s") && !list.contains("root's"));
    // ...and can edit/delete it.
    let r = bob
        .post(
            &format!("/dynamic_qrcode/{}", mine.id),
            &dynamic_form("bob's v2", "https://bob.example/2"),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let r = bob
        .post("/dynamic_qrcodes/delete", &format!("del_id={}", mine.id))
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(h.dynamics().await.len(), 1);

    // Super may assign any tenant user, but not a nonexistent one.
    let r = root
        .post(
            &format!("/dynamic_qrcode/{rid}"),
            &format!(
                "{}&id_owner=99999",
                dynamic_form("root's", "https://example.com")
            ),
        )
        .await;
    assert!(location(&r).starts_with("/dynamic_qrcode?edit=true"));
    let r = root
        .post(
            &format!("/dynamic_qrcode/{rid}"),
            &format!(
                "{}&id_owner={}",
                dynamic_form("root's", "https://example.com"),
                bob_user.id
            ),
        )
        .await;
    assert_eq!(location(&r), "/dynamic_qrcodes");
    assert_eq!(h.dynamics().await[0].owner_user_id, Some(bob_user.id));
}

#[tokio::test]
async fn bulk_zip_and_delete() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    for (i, label) in ["../evil name", "second", "third"].iter().enumerate() {
        c.post(
            "/dynamic_qrcode",
            &dynamic_form(label, &format!("https://example.com/{i}")),
        )
        .await;
    }
    c.post(
        "/static_qrcode/new/text",
        &format!("label=stat&text=hi&{OPTS}"),
    )
    .await;
    let dyns = h.dynamics().await;
    assert_eq!(dyns.len(), 3);

    // Zip of 2 of the 3: one entry per selected code, each a decodable PNG.
    let r = c
        .post(
            "/qrcodes/bulk",
            &format!(
                "action=download&type=dynamic&id={}&id={}",
                dyns[0].id, dyns[2].id
            ),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()[header::CONTENT_TYPE], "application/zip");
    let bytes = body_bytes(r).await;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), 2);
    let mut decoded = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let name = f.name().to_owned();
        assert!(!name.contains('/') && !name.contains(".."), "{name}");
        assert!(name.ends_with(".png"));
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        decoded.push(decode_qr(&buf));
    }
    for d in [&dyns[0], &dyns[2]] {
        let QrKind::Dynamic(dd) = &d.kind else {
            panic!()
        };
        assert!(decoded.contains(&format!("{BASE}/r/{}", dd.identifier.0)));
    }

    // type must be exactly dynamic|static.
    for ty in ["anything-else", "dynamic_qrcodes", "", "../static"] {
        let r = c
            .post(
                "/qrcodes/bulk",
                &format!("action=download&type={}&id={}", enc(ty), dyns[0].id),
            )
            .await;
        assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY, "type={ty:?}");
    }
    // A code of the other kind in the selection is refused.
    let st = h.statics().await[0].id;
    let r = c
        .post(
            "/qrcodes/bulk",
            &format!("action=download&type=dynamic&id={}&id={st}", dyns[0].id),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Unknown action / unknown id.
    let r = c
        .post(
            "/qrcodes/bulk",
            &format!("action=exec&type=dynamic&id={}", dyns[0].id),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let r = c
        .post("/qrcodes/bulk", "action=download&type=dynamic&id=999999")
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Empty selection bounces back with a message.
    let r = c
        .post("/qrcodes/bulk", "action=download&type=dynamic")
        .await;
    assert_eq!(location(&r), "/dynamic_qrcodes");

    // Bulk delete.
    let r = c
        .post(
            "/qrcodes/bulk",
            &format!(
                "action=delete&type=dynamic&id={}&id={}",
                dyns[0].id, dyns[1].id
            ),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(h.dynamics().await.len(), 1);
    assert_eq!(h.statics().await.len(), 1);
}

#[tokio::test]
async fn image_headers_svg_and_download_filename() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    let label = "a/b\"c ../x; Set-Cookie: x=1 \u{65e5}";
    // Control characters (header injection attempts) are rejected outright.
    let r = c
        .post(
            "/dynamic_qrcode",
            &dynamic_form("a\r\nSet-Cookie: x=1", "https://example.com"),
        )
        .await;
    assert_eq!(location(&r), "/dynamic_qrcode");
    assert!(h.dynamics().await.is_empty());
    let form = format!(
        "label={}&link=https%3A%2F%2Fexample.com&state=enable&foreground=%23112233&background=%23ffffff&level=L&size=300&format=svg",
        enc(label)
    );
    assert_eq!(
        c.post("/dynamic_qrcode", &form).await.status(),
        StatusCode::SEE_OTHER
    );
    let id = h.dynamics().await[0].id;

    let r = c.get(&format!("/qrcodes/{id}/image")).await;
    assert_eq!(r.headers()[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(
        r.headers()[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; style-src 'unsafe-inline'"
    );
    assert_eq!(r.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(r.headers().get(header::CONTENT_DISPOSITION).is_none());
    let svg = body_string(r).await;
    assert!(svg.starts_with("<svg") && svg.contains("#112233"));

    let r = c.get(&format!("/qrcodes/{id}/image?download=1")).await;
    let cd = r.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(cd.starts_with("attachment; filename=\""), "{cd}");
    assert!(cd.ends_with(".svg\""), "{cd}");
    assert!(
        cd.is_ascii() && !cd.contains('\r') && !cd.contains('\n'),
        "{cd}"
    );
    let name = &cd["attachment; filename=\"".len()..cd.len() - 1];
    assert!(
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)),
        "{name}"
    );

    // Unknown / non-numeric ids.
    assert_eq!(
        c.get("/qrcodes/999999/image").await.status(),
        StatusCode::NOT_FOUND
    );
    assert!(c.get("/qrcodes/abc/image").await.status().is_client_error());
}

#[tokio::test]
async fn list_parameters_are_safe_and_resolver_rejects_junk() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    for i in 0..17 {
        c.post(
            "/dynamic_qrcode",
            &dynamic_form(&format!("code {i}"), "https://example.com"),
        )
        .await;
    }
    for uri in [
        "/dynamic_qrcodes?order_by=id%3B+DROP+TABLE+x&order_dir=sideways&page=zzz",
        "/dynamic_qrcodes?order_by=scan&order_dir=asc&search_str=code",
        "/dynamic_qrcodes?search_str=%25_%5C",
        "/dynamic_qrcodes?page=2",
        "/dynamic_qrcodes?page=999999",
        "/static_qrcodes?order_by=scan",
    ] {
        assert_eq!(c.get(uri).await.status(), StatusCode::OK, "{uri}");
    }
    let p2 = body_string(c.get("/dynamic_qrcodes?page=2").await).await;
    assert!(p2.contains("code 0") && !p2.contains("code 16"));
    // search term is echoed escaped
    let xss = body_string(
        c.get("/dynamic_qrcodes?search_str=%22%3E%3Cscript%3Ealert(1)%3C/script%3E")
            .await,
    )
    .await;
    assert!(!xss.contains("<script>alert(1)"));

    // Public resolver: junk and unknown identifiers; no auth needed.
    for uri in [
        "/r/..%2F..%2Fetc%2Fpasswd",
        "/r/has%20space",
        "/r/not-valid!",
        "/r/Zzzzzzzzzz",
        "/read.php?id=Zzzzzzzzzz",
        "/read.php?id=%27%20OR%201%3D1",
        "/read.php?id=",
    ] {
        let r = h.public(uri).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    }
    assert_eq!(
        h.public("/read.php").await.status(),
        StatusCode::BAD_REQUEST
    );
}

/// PHP parity (`deleteQrcode`): non-supers may delete only codes they own;
/// shared ("All") codes and other users' codes are refused with a flash
/// failure, and the code survives.
#[tokio::test]
async fn non_super_can_delete_only_own_codes() {
    let h = harness().await;
    let root = h.login("root", "root-pass-1").await;
    h.add_member("alice", "alice-pass-1").await;
    // Shared (no owner) code created by the super.
    root.post(
        "/dynamic_qrcode",
        &format!(
            "{}&id_owner=",
            dynamic_form("shared", "https://example.com/s")
        ),
    )
    .await;
    let alice = h.login("alice", "alice-pass-1").await;
    alice
        .post(
            "/dynamic_qrcode",
            &dynamic_form("mine", "https://example.com/m"),
        )
        .await;
    let all = h.dynamics().await;
    let shared = all.iter().find(|c| c.label == "shared").unwrap();
    let mine = all.iter().find(|c| c.label == "mine").unwrap();

    let r = alice
        .post("/dynamic_qrcodes/delete", &format!("del_id={}", shared.id))
        .await;
    assert!(r.status().is_redirection());
    assert_eq!(h.dynamics().await.len(), 2, "shared code must survive");

    let r = alice
        .post(
            "/qrcodes/bulk",
            &format!("action=delete&type=dynamic&id={}&id={}", shared.id, mine.id),
        )
        .await;
    assert!(r.status().is_redirection());
    assert_eq!(h.dynamics().await.len(), 2, "bulk is all-or-nothing");

    alice
        .post("/dynamic_qrcodes/delete", &format!("del_id={}", mine.id))
        .await;
    let left = h.dynamics().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].label, "shared");

    // Super may delete anything.
    root.post("/dynamic_qrcodes/delete", &format!("del_id={}", left[0].id))
        .await;
    assert!(h.dynamics().await.is_empty());
}

/// PHP list parity: order by owner/identifier/link (dynamic) and type
/// (static); static search also matches the content.
#[tokio::test]
async fn php_sort_columns_and_static_content_search() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    for (l, u) in [("a", "https://zz.example/1"), ("b", "https://aa.example/2")] {
        c.post("/dynamic_qrcode", &dynamic_form(l, u)).await;
    }
    c.post(
        "/static_qrcode/new/text",
        &format!("label=s1&text=needle-xyz&{OPTS}"),
    )
    .await;
    c.post(
        "/static_qrcode/new/text",
        &format!("label=s2&text=other&{OPTS}"),
    )
    .await;
    let body = body_string(c.get("/dynamic_qrcodes?order_by=link&order_dir=Asc").await).await;
    assert!(body.find("aa.example").unwrap() < body.find("zz.example").unwrap());
    let body = body_string(c.get("/dynamic_qrcodes?order_by=identifier").await).await;
    assert!(body.contains("<table"));
    let body = body_string(c.get("/static_qrcodes?search_str=needle-xyz").await).await;
    assert!(body.contains("s1") && !body.contains(">s2<"), "{body}");
    let body = body_string(c.get("/static_qrcodes?order_by=type").await).await;
    assert!(body.contains("s1"));
}

fn cached_files(h: &H) -> usize {
    fn walk(p: &std::path::Path) -> usize {
        std::fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .map(|e| {
                        let p = e.path();
                        if p.is_dir() {
                            walk(&p)
                        } else {
                            1
                        }
                    })
                    .sum()
            })
            .unwrap_or(0)
    }
    walk(&h._dir.path().join("cache"))
}

/// The image cache is derived data but must not grow forever: deleting a
/// code (single or bulk) and editing its render options drop the old image.
#[tokio::test]
async fn cached_images_are_purged_on_delete_and_render_change() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    for i in 0..2 {
        c.post(
            "/dynamic_qrcode",
            &dynamic_form(&format!("c{i}"), &format!("https://example.com/{i}")),
        )
        .await;
    }
    let codes = h.dynamics().await;
    for code in &codes {
        assert_eq!(
            c.get(&format!("/qrcodes/{}/image", code.id)).await.status(),
            200
        );
    }
    assert_eq!(cached_files(&h), 2);

    // Target-only edit: same image, cache untouched.
    let body = format!(
        "label=c0&link={}&state=enable&{OPTS}",
        enc("https://example.com/changed")
    );
    c.post(&format!("/dynamic_qrcode/{}", codes[0].id), &body)
        .await;
    assert_eq!(cached_files(&h), 2);

    // Render change: old image dropped (new one appears on next view).
    let body = format!(
        "label=c0&link={}&state=enable&{}",
        enc("https://example.com/changed"),
        OPTS.replace("size=600", "size=300")
    );
    c.post(&format!("/dynamic_qrcode/{}", codes[0].id), &body)
        .await;
    assert_eq!(cached_files(&h), 1);
    c.get(&format!("/qrcodes/{}/image", codes[0].id)).await;
    assert_eq!(cached_files(&h), 2);

    c.post(
        "/dynamic_qrcodes/delete",
        &format!("del_id={}", codes[0].id),
    )
    .await;
    assert_eq!(cached_files(&h), 1);
    c.post(
        "/qrcodes/bulk",
        &format!("action=delete&type=dynamic&id={}", codes[1].id),
    )
    .await;
    assert_eq!(cached_files(&h), 0);
}

/// The lapse ladder as a scanner sees it, and abuse suspension.
#[tokio::test]
async fn scan_notice_ladder_and_suspension() {
    use qr_core::{ScanNotice, TenantStatus};
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("menu", "https://cafe.example/menu"),
    )
    .await;
    let code = h.dynamics().await.remove(0);
    let QrKind::Dynamic(d) = &code.kind else {
        panic!()
    };
    let path = format!("/r/{}", d.identifier.0);
    let tenant = h.super_ctx.tenant_id;

    // Delay: 200 notice, says it is billing, names the destination domain,
    // redirects via Refresh after N seconds, never indexed; scan counted.
    h.state
        .tenants
        .set_scan_notice(tenant, ScanNotice::Delay { seconds: 8 })
        .await
        .unwrap();
    let r = h.public(&path).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.headers()[header::REFRESH],
        "8; url=https://cafe.example/menu"
    );
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    assert!(r.headers()["x-robots-tag"]
        .to_str()
        .unwrap()
        .contains("noindex"));
    let b = body_string(r).await;
    assert!(b.contains("The subscription for this QR code is unpaid."));
    assert!(b.contains("cafe.example") && b.contains(">8<"));
    assert!(b.contains("/login"), "owner can sign in to renew");
    assert_eq!(scan_count(&h, code.id).await, 1);

    // Click-through: no automatic redirect, a continue button instead.
    h.state
        .tenants
        .set_scan_notice(tenant, ScanNotice::ClickThrough)
        .await
        .unwrap();
    let r = h.public(&path).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get(header::REFRESH).is_none());
    assert!(r.headers().get(header::LOCATION).is_none());
    let b = body_string(r).await;
    assert!(
        b.contains("Continue to cafe.example") && b.contains("href=\"https://cafe.example/menu\"")
    );
    assert_eq!(scan_count(&h, code.id).await, 2);

    // Paid again: straight redirect.
    h.state
        .tenants
        .set_scan_notice(tenant, ScanNotice::None)
        .await
        .unwrap();
    assert_eq!(h.public(&path).await.status(), StatusCode::FOUND);

    // Suspended (abuse): disabled, not counted.
    h.state
        .tenants
        .set_status(tenant, TenantStatus::Suspended)
        .await
        .unwrap();
    let r = h.public(&path).await;
    assert_eq!(r.status(), StatusCode::GONE);
    assert!(r.headers().get(header::LOCATION).is_none());
    assert_eq!(scan_count(&h, code.id).await, 3);
}

/// Entitlements gate writes, never reads or the resolver.
#[tokio::test]
async fn entitlements_gate_writes_but_not_reads_or_scans() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("keep", "https://example.com/k"),
    )
    .await;
    let code = h.dynamics().await.remove(0);
    let QrKind::Dynamic(d) = &code.kind else {
        panic!()
    };
    let set = |e: Entitlements| *h.ent.0.lock().unwrap() = e;

    // No dynamic codes on this plan: create and edit refused, static fine.
    set(Entitlements {
        dynamic_codes: false,
        ..Entitlements::ALL
    });
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("nope", "https://example.com/n"),
    )
    .await;
    c.post(
        &format!("/dynamic_qrcode/{}", code.id),
        &dynamic_form("renamed", "https://example.com/x"),
    )
    .await;
    let dyns = h.dynamics().await;
    assert_eq!(dyns.len(), 1);
    assert_eq!(dyns[0].label, "keep");
    c.post(
        "/static_qrcode/new/text",
        &format!("label=s&text=hi&{OPTS}"),
    )
    .await;
    assert_eq!(h.statics().await.len(), 1);

    // A code limit: at the limit creating is refused, but the existing code
    // stays editable; deleting frees a slot.
    set(Entitlements {
        max_dynamic_codes: Some(1),
        ..Entitlements::ALL
    });
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("over", "https://example.com/o"),
    )
    .await;
    assert_eq!(h.dynamics().await.len(), 1);
    c.post(
        &format!("/dynamic_qrcode/{}", code.id),
        &dynamic_form("keep", "https://example.com/k2"),
    )
    .await;
    assert_eq!(h.dynamics().await.len(), 1);
    set(Entitlements {
        max_dynamic_codes: Some(2),
        ..Entitlements::ALL
    });
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("second", "https://example.com/s"),
    )
    .await;
    assert_eq!(h.dynamics().await.len(), 2);
    let second = h
        .dynamics()
        .await
        .into_iter()
        .find(|q| q.label == "second")
        .unwrap();
    h.state
        .qrcodes
        .delete(&h.super_ctx, second.id)
        .await
        .unwrap();
    assert_eq!(h.dynamics().await.len(), 1);

    // Read-only (lapsed): no creating or editing of any kind...
    set(Entitlements {
        read_only: true,
        ..Entitlements::ALL
    });
    let r = c
        .post(
            "/static_qrcode/new/text",
            &format!("label=s2&text=hi&{OPTS}"),
        )
        .await;
    assert!(r.status().is_redirection());
    assert_eq!(h.statics().await.len(), 1);
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("nope", "https://example.com/n"),
    )
    .await;
    assert_eq!(h.dynamics().await.len(), 1);
    // ...but lists, images and scans still work, and delete is allowed.
    assert_eq!(c.get("/dynamic_qrcodes").await.status(), StatusCode::OK);
    assert_eq!(
        c.get(&format!("/qrcodes/{}/image", code.id)).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        h.public(&format!("/r/{}", d.identifier.0)).await.status(),
        StatusCode::FOUND
    );
    let st = h.statics().await[0].id;
    c.post("/static_qrcodes/delete", &format!("del_id={st}"))
        .await;
    assert!(h.statics().await.is_empty());
}

#[tokio::test]
async fn active_domain_serves_its_codes_by_host() {
    let h = harness().await;
    let dom = h
        .state
        .domains
        .create(
            &h.super_ctx,
            NewDomain {
                owner_user_id: h.super_ctx.actor,
                fqdn: "Go.Cafe.Example".into(),
                kind: DomainKind::Custom,
                verification_txt: "t".into(),
            },
        )
        .await
        .unwrap();
    let code = h
        .state
        .qrcodes
        .create(
            &h.super_ctx,
            NewQrcode {
                owner_user_id: None,
                label: "parked".into(),
                render: RenderOptions::default(),
                kind: QrKind::Dynamic(Dynamic {
                    identifier: Identifier::generate(),
                    domain_id: Some(dom.id),
                    target: url::Url::parse("https://cafe.example/menu").unwrap(),
                    state: QrState::Enabled,
                    scan_count: 0,
                }),
            },
        )
        .await
        .unwrap();
    let QrKind::Dynamic(d) = &code.kind else {
        panic!()
    };
    let path = format!("/r/{}", d.identifier.0);
    let scan = |host: &'static str| {
        let app = h.app.clone();
        let path = path.clone();
        async move {
            app.oneshot(
                Request::get(&path)
                    .header(header::HOST, host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
        }
    };

    // Pending domain: nothing answers for the code anywhere.
    assert_eq!(
        scan("go.cafe.example").await.status(),
        StatusCode::NOT_FOUND
    );
    h.state
        .domains
        .set_domain_status(dom.id, DomainStatus::Active, chrono::Utc::now())
        .await
        .unwrap();
    // Active: served on its own host (any case, any port) and nowhere else.
    let r = scan("GO.cafe.example:8443").await;
    assert!(r.status().is_redirection(), "{}", r.status());
    assert_eq!(r.headers()[header::LOCATION], "https://cafe.example/menu");
    assert_eq!(
        scan("qr.example.test").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn scans_record_device_os_and_daily_visitor_but_not_ip() {
    use axum::extract::ConnectInfo;
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    c.post(
        "/dynamic_qrcode",
        &dynamic_form("menu", "https://cafe.example/menu"),
    )
    .await;
    let code = h.dynamics().await.remove(0);
    let QrKind::Dynamic(d) = &code.kind else {
        panic!()
    };
    let path = format!("/r/{}", d.identifier.0);
    let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) Mobile/15E148";
    let scan = |ip: Option<&'static str>, ua: &'static str| {
        let app = h.app.clone();
        let path = path.clone();
        async move {
            let mut req = Request::get(&path)
                .header(header::HOST, "qr.example.test")
                .header(header::USER_AGENT, ua)
                .body(Body::empty())
                .unwrap();
            if let Some(ip) = ip {
                req.extensions_mut()
                    .insert(ConnectInfo(std::net::SocketAddr::new(
                        ip.parse().unwrap(),
                        5555,
                    )));
            }
            let r = app.oneshot(req).await.unwrap();
            assert!(r.status().is_redirection());
        }
    };
    scan(Some("203.0.113.9"), iphone).await;
    scan(Some("203.0.113.9"), iphone).await;
    scan(Some("198.51.100.7"), iphone).await;
    scan(None, "curl/8.5.0").await;

    let ev = h
        .state
        .qrcodes
        .recent_scans(&h.super_ctx, code.id, 10)
        .await
        .unwrap();
    assert_eq!(ev.len(), 4);
    let bot = &ev
        .iter()
        .find(|e| e.meta.device == Some(DeviceClass::Bot))
        .unwrap()
        .meta;
    assert_eq!(bot.visitor, None, "no address, no visitor hash");
    let people: Vec<_> = ev
        .iter()
        .filter(|e| e.meta.device == Some(DeviceClass::Mobile))
        .collect();
    assert_eq!(people.len(), 3);
    assert!(people
        .iter()
        .all(|e| e.meta.os == Some(Os::Ios) && e.meta.country.is_none()));
    let mut visitors: Vec<_> = people
        .iter()
        .map(|e| e.meta.visitor.clone().unwrap())
        .collect();
    visitors.sort();
    visitors.dedup();
    assert_eq!(visitors.len(), 2, "same IP+UA on one day = one visitor");
    assert!(visitors
        .iter()
        .all(|v| !v.contains("203.0.113.9") && v.len() == 32));
    assert_eq!(scan_count(&h, code.id).await, 4);
}

// ---- custom domains seam (inert in CE: no domains exist) ------------------

async fn add_domain(h: &H, fqdn: &str, active: bool) -> Domain {
    let dom = h
        .state
        .domains
        .create(
            &h.super_ctx,
            NewDomain {
                owner_user_id: h.super_ctx.actor,
                fqdn: fqdn.into(),
                kind: DomainKind::Custom,
                verification_txt: "t".into(),
            },
        )
        .await
        .unwrap();
    if active {
        h.state
            .domains
            .set_domain_status(dom.id, DomainStatus::Active, chrono::Utc::now())
            .await
            .unwrap();
    }
    dom
}

fn domain_of(c: &Qrcode) -> Option<DomainId> {
    match &c.kind {
        QrKind::Dynamic(d) => d.domain_id,
        _ => panic!(),
    }
}

#[tokio::test]
async fn ce_without_domains_shows_no_domain_picker_and_rejects_the_field() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    let form = body_string(c.get("/dynamic_qrcode").await).await;
    assert!(!form.contains("domain_id") && !form.contains("Shared domain"));

    // A pending domain is not usable either.
    let pending = add_domain(&h, "wait.example.test", false).await;
    let form = body_string(c.get("/dynamic_qrcode").await).await;
    assert!(!form.contains("name=\"domain_id\""));

    // A forged domain_id is refused: nothing is created.
    for id in [pending.id.0, 999] {
        let r = c
            .post(
                "/dynamic_qrcode",
                &format!(
                    "{}&domain_id={id}",
                    dynamic_form("Forged", "https://example.com/a")
                ),
            )
            .await;
        assert_eq!(location(&r), "/dynamic_qrcode");
    }
    assert!(h.dynamics().await.is_empty());
}

#[tokio::test]
async fn code_on_a_domain_gets_the_root_link_everywhere_and_cannot_change_domain() {
    let h = harness().await;
    let c = h.login("root", "root-pass-1").await;
    let dom = add_domain(&h, "go.cafe.example", true).await;
    let other = add_domain(&h, "other.cafe.example", true).await;

    // The picker: shared first, then the active domains.
    let form = body_string(c.get("/dynamic_qrcode").await).await;
    assert!(form.contains("name=\"domain_id\""));
    assert!(form.contains("Shared domain (qr.example.test)"));
    assert!(form.contains("go.cafe.example") && form.contains("other.cafe.example"));

    // Plan without custom domains: no picker, and the field is refused.
    {
        let mut e = Entitlements::ALL;
        e.custom_domains = false;
        *h.ent.0.lock().unwrap() = e;
    }
    assert!(!body_string(c.get("/dynamic_qrcode").await)
        .await
        .contains("name=\"domain_id\""));
    let r = c
        .post(
            "/dynamic_qrcode",
            &format!(
                "{}&domain_id={}",
                dynamic_form("Nope", "https://example.com/a"),
                dom.id
            ),
        )
        .await;
    assert_eq!(location(&r), "/dynamic_qrcode");
    assert!(h.dynamics().await.is_empty());
    *h.ent.0.lock().unwrap() = Entitlements::ALL;

    // Create on the domain, and a shared one for contrast.
    let r = c
        .post(
            "/dynamic_qrcode",
            &format!(
                "{}&domain_id={}",
                dynamic_form("On domain", "https://example.com/a"),
                dom.id
            ),
        )
        .await;
    assert_eq!(location(&r), "/dynamic_qrcodes");
    c.post(
        "/dynamic_qrcode",
        &format!(
            "{}&domain_id=",
            dynamic_form("Shared", "https://example.com/b")
        ),
    )
    .await;
    let all = h.dynamics().await;
    let on = all.iter().find(|c| c.label == "On domain").unwrap();
    let shared = all.iter().find(|c| c.label == "Shared").unwrap();
    assert_eq!(domain_of(on), Some(dom.id));
    assert_eq!(domain_of(shared), None);
    let ident = |c: &Qrcode| match &c.kind {
        QrKind::Dynamic(d) => d.identifier.0.clone(),
        _ => panic!(),
    };

    // Encoded link: root path on the domain, /r/ on the platform host.
    let img = |id| {
        let c = &c;
        async move { body_bytes(c.get(&format!("/qrcodes/{id}/image")).await).await }
    };
    assert_eq!(
        decode_qr(&img(on.id).await),
        format!("https://go.cafe.example/{}", ident(on))
    );
    assert_eq!(
        decode_qr(&img(shared.id).await),
        format!("{BASE}/r/{}", ident(shared))
    );

    // Bulk download renders the same links.
    let r = c
        .post(
            "/qrcodes/bulk",
            &format!("action=download&type=dynamic&id={}&id={}", on.id, shared.id),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let zip_bytes = body_bytes(r).await;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    let mut decoded = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        decoded.push(decode_qr(&buf));
    }
    decoded.sort();
    let mut want = vec![
        format!("https://go.cafe.example/{}", ident(on)),
        format!("{BASE}/r/{}", ident(shared)),
    ];
    want.sort();
    assert_eq!(decoded, want);

    // The list names the domain of a parked code.
    let list = body_string(c.get("/dynamic_qrcodes").await).await;
    assert!(list.contains("go.cafe.example"));

    // Edit: domain is shown disabled, never as a select.
    let edit = body_string(
        c.get(&format!("/dynamic_qrcode?edit=true&id={}", on.id))
            .await,
    )
    .await;
    assert!(edit.contains("go.cafe.example"));
    assert!(
        edit.contains("Can&#39;t be changed on a code that may already be printed.")
            || edit.contains("Can't be changed on a code that may already be printed.")
    );
    assert!(!edit.contains("name=\"domain_id\""));
    assert!(edit.contains("id=\"domain_shown\"") && edit.contains("disabled"));

    // A forged changed value is refused and the domain stays; the same value
    // (or none) is fine.
    for forged in [other.id.0.to_string(), String::new()] {
        let r = c
            .post(
                &format!("/dynamic_qrcode/{}", on.id),
                &format!(
                    "{}&domain_id={forged}",
                    dynamic_form("Renamed", "https://example.com/z")
                ),
            )
            .await;
        assert_eq!(
            location(&r),
            format!("/dynamic_qrcode?edit=true&id={}", on.id)
        );
    }
    let r = c
        .post(
            &format!("/dynamic_qrcode/{}", on.id),
            &format!(
                "{}&domain_id={}",
                dynamic_form("Renamed", "https://example.com/z"),
                dom.id
            ),
        )
        .await;
    assert_eq!(location(&r), "/dynamic_qrcodes");
    let r = c
        .post(
            &format!("/dynamic_qrcode/{shared_id}", shared_id = shared.id),
            &format!(
                "{}&domain_id={}",
                dynamic_form("Shared2", "https://example.com/q"),
                dom.id
            ),
        )
        .await;
    assert_eq!(
        location(&r),
        format!("/dynamic_qrcode?edit=true&id={}", shared.id)
    );
    let all = h.dynamics().await;
    let on2 = all.iter().find(|c| c.id == on.id).unwrap();
    assert_eq!(on2.label, "Renamed");
    assert_eq!(domain_of(on2), Some(dom.id));
    assert_eq!(
        domain_of(all.iter().find(|c| c.id == shared.id).unwrap()),
        None
    );
    // Image unchanged by the edit.
    assert_eq!(
        decode_qr(&img(on.id).await),
        format!("https://go.cafe.example/{}", ident(on))
    );
}

#[tokio::test]
async fn hosted_edition_gets_a_manage_domains_option_and_link() {
    let h = harness_with(Some("/domains")).await;
    let c = h.login("root", "root-pass-1").await;

    // No active domain yet: the picker still offers the way to the page.
    let form = body_string(c.get("/dynamic_qrcode").await).await;
    assert!(form.contains("name=\"domain_id\""));
    assert!(form.contains("Shared domain (qr.example.test)"));
    assert!(form.contains("value=\"__manage_domains\""));
    assert!(form.contains("data-manage-url=\"/domains\""));
    assert!(form.contains("<a href=\"/domains\">Manage domains</a>"));

    // With domains: shared, the domains, then the manage option last.
    add_domain(&h, "go.cafe.example", true).await;
    let form = body_string(c.get("/dynamic_qrcode").await).await;
    let at = |n: &str| form.find(n).unwrap_or_else(|| panic!("no {n}"));
    assert!(at("Shared domain") < at("go.cafe.example"));
    assert!(at("go.cafe.example") < at("value=\"__manage_domains\""));

    // Not on the plan: nothing at all, link included.
    {
        let mut e = Entitlements::ALL;
        e.custom_domains = false;
        *h.ent.0.lock().unwrap() = e;
    }
    let form = body_string(c.get("/dynamic_qrcode").await).await;
    assert!(!form.contains("domain_id") && !form.contains("Manage domains"));
}

#[tokio::test]
async fn submitting_the_manage_option_creates_nothing() {
    let h = harness_with(Some("/domains")).await;
    let c = h.login("root", "root-pass-1").await;
    let r = c
        .post(
            "/dynamic_qrcode",
            &format!(
                "{}&domain_id=__manage_domains",
                dynamic_form("Nav", "https://example.com/a")
            ),
        )
        .await;
    assert_eq!(location(&r), "/dynamic_qrcode");
    assert!(h.dynamics().await.is_empty());
}

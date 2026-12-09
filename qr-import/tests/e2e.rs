//! End-to-end: PHP-shaped fixture rows (REAL bcrypt hashes produced by PHP's
//! `password_hash`, entity encoding and display templates produced by the PHP
//! generator script) -> `run` -> real SQLite -> the real CE app (login,
//! resolver, image endpoint).

use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use qr_core::*;
use qr_db_sqlite::SqliteBackend;
use qr_import::source::{MemorySource, RawDynamic, RawStatic, RawUser, SourceData};
use qr_import::{open_target, run, IdMap, RunOptions, RunResult, TransformOptions};
use qr_web::Config;
use serde::Deserialize;
use std::collections::HashMap;
use tower::ServiceExt;

const BASE: &str = "https://qr.example.test";

// --------------------------------------------------------------- fixture

#[derive(Deserialize)]
struct FxUser {
    #[serde(flatten)]
    raw: RawUser,
    plain: String,
}
#[derive(Deserialize)]
struct FxDyn {
    #[serde(flatten)]
    raw: RawDynamic,
    decoded_filename: String,
    decoded_link: String,
}
#[derive(Deserialize)]
struct FxStatic {
    #[serde(flatten)]
    raw: RawStatic,
    decoded_filename: String,
    expected_payload: String,
}
#[derive(Deserialize)]
struct Fixture {
    users: Vec<FxUser>,
    dynamic: Vec<FxDyn>,
    statics: Vec<FxStatic>,
}

fn fixture() -> Fixture {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/php_fixture.json"
    );
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn source_of(f: &Fixture) -> SourceData {
    SourceData {
        users: f.users.iter().map(|u| u.raw.clone()).collect(),
        dynamic: f.dynamic.iter().map(|d| d.raw.clone()).collect(),
        statics: f.statics.iter().map(|s| s.raw.clone()).collect(),
    }
}

fn opts(commit: bool) -> RunOptions {
    RunOptions {
        transform: TransformOptions {
            source_tz: "Europe/Berlin".parse().unwrap(),
            ..TransformOptions::default()
        },
        commit,
    }
}

struct Env {
    dir: tempfile::TempDir,
    url: String,
    db: SqliteBackend,
}

async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("data/new.db").display());
    let db = open_target(&url).await.unwrap();
    Env { dir, url, db }
}

async fn imported() -> (Env, Fixture, RunResult) {
    let e = env().await;
    let f = fixture();
    let r = run(&MemorySource(source_of(&f)), &e.db, &opts(true))
        .await
        .unwrap();
    (e, f, r)
}

async fn app(e: &Env) -> Router {
    // A fresh backend on the same file, as the real server would open it.
    let db = SqliteBackend::connect(&e.url).await.unwrap();
    let cfg = Config {
        base_url: BASE.into(),
        ..Config::default()
    };
    qr_ce::build_app(cfg, db, e.dir.path().join("cache")).await
}

fn super_ctx(tenant: TenantId) -> TenantContext {
    TenantContext {
        tenant_id: tenant,
        actor: UserId(0),
        role: Role::Super,
    }
}

async fn all_codes(db: &SqliteBackend, tenant: TenantId) -> Vec<Qrcode> {
    let ctx = super_ctx(tenant);
    let mut out = Vec::new();
    for kind in [KindFilter::Dynamic, KindFilter::Static] {
        out.extend(
            QrcodeRepository::list(
                db,
                &ctx,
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
            .items,
        );
    }
    out
}

fn new_id(map: &IdMap, table: &str, source: i64) -> i64 {
    map.qrcodes
        .iter()
        .find(|m| m.source_table == table && m.source_id == source)
        .unwrap_or_else(|| panic!("no map entry for {table} #{source}"))
        .new_id
}

fn user_id(map: &IdMap, source: i64) -> i64 {
    map.users
        .iter()
        .find(|m| m.source_id == source)
        .unwrap()
        .new_id
}

// -------------------------------------------------------------- HTTP bits

async fn bytes(r: Response<Body>) -> Vec<u8> {
    r.into_body().collect().await.unwrap().to_bytes().to_vec()
}

fn enc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

async fn login_raw(app: &Router, user: &str, pass: &str) -> Response<Body> {
    app.clone()
        .oneshot(
            Request::post("/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "username={}&password={}",
                    enc(user),
                    enc(pass)
                )))
                .unwrap(),
        )
        .await
        .unwrap()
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

async fn login_ok(app: &Router, user: &str, pass: &str) -> String {
    let r = login_raw(app, user, pass).await;
    assert!(
        r.status().is_redirection() && r.headers()[header::LOCATION] != "/login",
        "login of {user:?} failed: {} -> {:?}",
        r.status(),
        r.headers().get(header::LOCATION)
    );
    session_cookie(&r)
}

async fn public_get(app: &Router, uri: &str) -> Response<Body> {
    app.clone()
        .oneshot(
            Request::get(uri)
                .header(header::HOST, "qr.example.test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

fn decode_png(png: &[u8]) -> String {
    let img = image::load_from_memory(png).unwrap().to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(img);
    let grids = prepared.detect_grids();
    assert_eq!(grids.len(), 1, "expected one QR code");
    grids[0].decode().expect("decodes").1
}

// ------------------------------------------------------------------ tests

#[tokio::test(flavor = "multi_thread")]
async fn counts_mappings_and_rows() {
    let (e, f, r) = imported().await;
    let rep = &r.report;
    assert!(rep.committed && !rep.dry_run);
    assert_eq!((rep.users.read, rep.users.imported), (6, 6));
    assert_eq!(
        (rep.dynamic.read, rep.dynamic.imported, rep.dynamic.skipped),
        (6, 4, 2)
    );
    assert_eq!(
        (rep.statics.read, rep.statics.imported, rep.statics.skipped),
        (8, 8, 0)
    );
    let skipped: Vec<_> = rep.skipped_issues().filter_map(|i| i.source_id).collect();
    assert_eq!(skipped, vec![3, 5], "bad link + duplicate identifier");

    let out = r.outcome.as_ref().unwrap();
    assert!(out.committed);
    let tenant = out.tenant_id;

    // Users: renames, roles, emails.
    let ctx = super_ctx(tenant);
    let users = UserRepository::list_all(&e.db, &ctx).await.unwrap();
    let by_name: HashMap<_, _> = users.iter().map(|u| (u.username.clone(), u)).collect();
    assert_eq!(
        {
            let mut n: Vec<_> = by_name.keys().cloned().collect();
            n.sort();
            n
        },
        vec![
            "Alice_2",
            "Bob_Smith",
            "J\u{f6}rg",
            "alice",
            "bob_example.com",
            "root"
        ]
    );
    assert_eq!(by_name["root"].role, Role::Super);
    assert_eq!(by_name["alice"].role, Role::Admin);
    assert_eq!(by_name["Alice_2"].role, Role::Member);
    assert_eq!(
        by_name["bob_example.com"].email.as_deref(),
        Some("bob@example.com")
    );
    assert_eq!(by_name["alice"].password_hash, f.users[1].raw.password);
    assert_eq!(rep.renamed_users.len(), 3);
    assert_eq!(r.map.users.len(), 6);

    // Codes.
    let codes = all_codes(&e.db, tenant).await;
    assert_eq!(codes.len(), 12);
    let ids: std::collections::HashSet<_> = codes.iter().map(|c| c.id.0).collect();
    assert_eq!(ids.len(), 12, "one unified id space");
    let alice = UserId(user_id(&r.map, 2));

    let find_dyn = |ident: &str| {
        codes
            .iter()
            .find(|c| matches!(&c.kind, QrKind::Dynamic(d) if d.identifier.0 == ident))
            .unwrap_or_else(|| panic!("no code {ident}"))
    };
    let c1 = find_dyn("Ab3Zk");
    assert_eq!(c1.id.0, new_id(&r.map, "dynamic", 1));
    assert_eq!(c1.label, f.dynamic[0].decoded_filename);
    assert_eq!(c1.owner_user_id, Some(alice));
    assert_eq!(c1.created_by, UserId(user_id(&r.map, 1)));
    assert_eq!(c1.render.format, ImageFormat::Png);
    assert_eq!(c1.render.size_px, 300);
    // 2023-06-15 14:30 Berlin (CEST, +2) = 12:30Z; updated 08:00 -> 06:00Z.
    assert_eq!(c1.created_at.to_rfc3339(), "2023-06-15T12:30:00+00:00");
    assert_eq!(c1.updated_at.to_rfc3339(), "2023-06-16T06:00:00+00:00");
    let QrKind::Dynamic(d1) = &c1.kind else {
        panic!()
    };
    assert_eq!(d1.scan_count, 42);
    assert_eq!(d1.state, QrState::Enabled);
    assert_eq!(d1.target.as_str(), f.dynamic[0].decoded_link);

    let c2 = find_dyn("Qwe12345");
    assert_eq!(c2.owner_user_id, None);
    assert_eq!(c2.render.format, ImageFormat::Svg);
    assert!(
        matches!(&c2.kind, QrKind::Dynamic(d) if d.state == QrState::Disabled && d.scan_count == 7)
    );
    // Orphan owner -> shared; unknown creator 77 -> first Super; jpg -> Png.
    let c4 = find_dyn("orph1");
    assert_eq!(c4.owner_user_id, None);
    assert_eq!(c4.created_by, UserId(user_id(&r.map, 1)));
    assert_eq!(c4.render.format, ImageFormat::Png);
    // 2024-03-31 02:30 does not exist in Berlin -> shifted to 01:30Z.
    assert_eq!(c4.created_at.to_rfc3339(), "2024-03-31T01:30:00+00:00");
    // svgbw -> Svg; ambiguous 2024-10-27 02:30 -> first (CEST) = 00:30Z.
    let c6 = find_dyn("u9Xy");
    assert_eq!(c6.render.format, ImageFormat::Svg);
    assert_eq!(c6.created_at.to_rfc3339(), "2024-10-27T00:30:00+00:00");
    assert_eq!(c6.label, f.dynamic[5].decoded_filename);

    // Statics: every payload is the original PHP one (vcard excepted).
    for s in &f.statics {
        let id = QrcodeId(new_id(&r.map, "static", s.raw.id));
        let c = codes.iter().find(|c| c.id == id).unwrap();
        assert_eq!(c.label, s.decoded_filename);
        let QrKind::Static(StaticContent::Text { text }) = &c.kind else {
            panic!("static must import as Text")
        };
        if s.raw.kind == "vcard" {
            assert!(text.contains("Full name: Jo Doe"), "{text}");
        } else {
            assert_eq!(
                text, &s.expected_payload,
                "payload of static #{} ({})",
                s.raw.id, s.raw.kind
            );
        }
    }
    let fid = rep.static_fidelity_counts();
    assert_eq!(fid["exact"], 1);
    assert_eq!(fid["degraded"], 1);
    assert_eq!(fid["reconstructed"], 6);

    // The map file content.
    let m = r
        .map
        .qrcodes
        .iter()
        .find(|m| m.source_table == "dynamic" && m.source_id == 1)
        .unwrap();
    assert_eq!(m.identifier.as_deref(), Some("Ab3Zk"));
    let m = r
        .map
        .qrcodes
        .iter()
        .find(|m| m.source_table == "static" && m.source_id == 4)
        .unwrap();
    assert_eq!(m.original_type.as_deref(), Some("wifi"));
    assert!(serde_json::to_string(&r.map)
        .unwrap()
        .contains("\"original_type\":\"wifi\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_php_passwords_log_in_and_are_rehashed_to_argon2id() {
    let (e, f, r) = imported().await;
    let app = app(&e).await;
    let ctx = super_ctx(r.outcome.as_ref().unwrap().tenant_id);
    let get_hash = |name: &'static str| {
        let db = e.db.clone();
        async move {
            UserRepository::find_by_login_identifier(&db, name)
                .await
                .unwrap()
                .unwrap()
                .password_hash
        }
    };
    assert!(
        get_hash("alice").await.starts_with("$2y$"),
        "stored verbatim"
    );

    // alice: PHP bcrypt hash -> works, then upgraded.
    login_ok(&app, "alice", "alice-pw-22").await;
    let after = get_hash("alice").await;
    assert!(after.starts_with("$argon2id$"), "rehashed: {after}");
    // ...and keeps working with the new hash.
    login_ok(&app, "alice", "alice-pw-22").await;
    assert_eq!(get_hash("alice").await, after, "no needless rehash");

    // Wrong password is still refused.
    let bad = login_raw(&app, "alice", "nope").await;
    assert_eq!(bad.headers()[header::LOCATION], "/login");

    // Renamed users: the original email-shaped name still logs in (as email),
    // the sanitised name too; spaces became '_'.
    login_ok(&app, "bob@example.com", "bob-pw-333").await;
    login_ok(&app, "BOB_example.com", "bob-pw-333").await;
    login_ok(&app, "Bob_Smith", "smith pw 44").await;
    login_ok(&app, "J\u{f6}rg", "jorg-pw-666").await;
    login_ok(&app, "root", "root-pass-1").await;
    // The case-colliding user #5 now lives under "Alice_2".
    login_ok(&app, "Alice_2", "alice2-pw-5").await;
    let refused = login_raw(&app, "Bob Smith", "smith pw 44").await;
    assert_eq!(
        refused.headers()[header::LOCATION],
        "/login",
        "old spelled name is gone"
    );

    // Every fixture hash was a real PHP hash.
    assert!(f
        .users
        .iter()
        .all(|u| u.raw.password.starts_with("$2y$") && !u.plain.is_empty()));
    let _ = ctx;
}

#[tokio::test(flavor = "multi_thread")]
async fn resolver_serves_imported_dynamic_codes_both_urls() {
    let (e, f, r) = imported().await;
    let app = app(&e).await;
    for (ident, src) in [("Ab3Zk", 0usize), ("orph1", 3), ("u9Xy", 5)] {
        let want = url::Url::parse(&f.dynamic[src].decoded_link).unwrap();
        for uri in [format!("/r/{ident}"), format!("/read.php?id={ident}")] {
            let resp = public_get(&app, &uri).await;
            assert_eq!(resp.status(), StatusCode::FOUND, "{uri}");
            assert_eq!(
                resp.headers()[header::LOCATION].to_str().unwrap(),
                want.as_str(),
                "{uri}"
            );
        }
    }
    // The Location is the DECODED link (not "&amp;").
    let resp = public_get(&app, "/read.php?id=Ab3Zk").await;
    assert_eq!(
        resp.headers()[header::LOCATION],
        "https://example.com/page?a=1&b=2"
    );
    // Disabled -> 410; skipped (bad link) -> 404; duplicate kept the first.
    assert_eq!(
        public_get(&app, "/r/Qwe12345").await.status(),
        StatusCode::GONE
    );
    assert_eq!(
        public_get(&app, "/r/bad001").await.status(),
        StatusCode::NOT_FOUND
    );
    let dup = public_get(&app, "/r/Ab3Zk").await;
    assert_ne!(dup.headers()[header::LOCATION], "https://example.com/dup");

    // Scans were counted on top of the imported count (42 + 2 + 1 + 1 ...).
    let codes = all_codes(&e.db, r.outcome.as_ref().unwrap().tenant_id).await;
    let c = codes
        .iter()
        .find(|c| matches!(&c.kind, QrKind::Dynamic(d) if d.identifier.0 == "Ab3Zk"))
        .unwrap();
    let QrKind::Dynamic(d) = &c.kind else {
        panic!()
    };
    assert_eq!(d.scan_count, 42 + 4, "imported 42 + four resolves above");
}

#[tokio::test(flavor = "multi_thread")]
async fn static_images_decode_to_the_original_payload() {
    let (e, f, r) = imported().await;
    let app = app(&e).await;
    let cookie = login_ok(&app, "root", "root-pass-1").await;
    let mut decoded = 0;
    for s in &f.statics {
        let id = new_id(&r.map, "static", s.raw.id);
        let resp = app
            .clone()
            .oneshot(
                Request::get(format!("/qrcodes/{id}/image"))
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "static #{}", s.raw.id);
        let ct = resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .to_owned();
        let body = bytes(resp).await;
        match s.raw.format.as_deref() {
            Some("svg") => assert_eq!(ct, "image/svg+xml"),
            _ => {
                assert_eq!(ct, "image/png");
                if s.raw.kind != "vcard" {
                    assert_eq!(
                        decode_png(&body),
                        s.expected_payload,
                        "static #{} ({})",
                        s.raw.id,
                        s.raw.kind
                    );
                    decoded += 1;
                }
            }
        }
    }
    // text, email, wifi, 2fa, paypal(eps->png), location = 6 PNGs compared.
    assert_eq!(decoded, 6);

    // A dynamic image encodes the resolver URL, which serves the old target.
    let id = new_id(&r.map, "dynamic", 1);
    let resp = app
        .clone()
        .oneshot(
            Request::get(format!("/qrcodes/{id}/image"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(decode_png(&bytes(resp).await), format!("{BASE}/r/Ab3Zk"));
}

#[tokio::test(flavor = "multi_thread")]
async fn dry_run_leaves_the_database_untouched() {
    let e = env().await;
    let f = fixture();
    let dry = run(&MemorySource(source_of(&f)), &e.db, &opts(false))
        .await
        .unwrap();
    assert!(dry.report.dry_run && !dry.report.committed);
    assert!(!dry.outcome.as_ref().unwrap().committed);
    assert!(dry.report.to_text().contains("DRY RUN"));
    assert!(e.db.target_contents().await.unwrap().is_empty());
    let (tenants,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tenants")
        .fetch_one(e.db.pool())
        .await
        .unwrap();
    assert_eq!(tenants, 0, "not even the default tenant was left behind");
    let (seq,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_sequence WHERE name IN ('users','qrcodes') AND seq > 0",
    )
    .fetch_one(e.db.pool())
    .await
    .unwrap();
    assert_eq!(seq, 0);

    // Committing afterwards works and hands out the very ids the dry run promised.
    let real = run(&MemorySource(source_of(&f)), &e.db, &opts(true))
        .await
        .unwrap();
    assert!(real.report.committed);
    let ids = |m: &IdMap| m.qrcodes.iter().map(|q| q.new_id).collect::<Vec<_>>();
    assert_eq!(ids(&dry.map), ids(&real.map));
    assert!(dry.map.dry_run && !real.map.dry_run);
}

#[tokio::test(flavor = "multi_thread")]
async fn non_empty_target_is_refused() {
    let (e, f, _) = imported().await;
    let err = run(&MemorySource(source_of(&f)), &e.db, &opts(true))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("refusing to import"), "{err}");
    // Also enforced inside the backend's transaction.
    let (batch, _) = qr_import::transform(&source_of(&f), &opts(true).transform);
    let err = e.db.import_batch(&batch, true).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(m) if m.contains("not empty")));
    // Nothing doubled.
    assert_eq!(e.db.target_contents().await.unwrap().users, 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seeded_default_tenant_alone_does_not_block_the_import() {
    let e = env().await;
    TenantRepository::ensure_default(&e.db).await.unwrap();
    let r = run(&MemorySource(source_of(&fixture())), &e.db, &opts(true))
        .await
        .unwrap();
    assert!(r.report.committed);
    let (tenants,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tenants")
        .fetch_one(e.db.pool())
        .await
        .unwrap();
    assert_eq!(tenants, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn strict_mode_writes_nothing_when_rows_are_skipped() {
    let e = env().await;
    let f = fixture();
    let mut o = opts(true);
    o.transform.strict = true;
    let r = run(&MemorySource(source_of(&f)), &e.db, &o).await.unwrap();
    assert!(r.aborted_by_strict);
    assert!(r.outcome.is_none());
    assert!(e.db.target_contents().await.unwrap().is_empty());
    assert!(r.report.to_text().contains("STRICT"));

    // Without the offending rows strict passes.
    let mut clean = source_of(&f);
    clean.dynamic.retain(|d| d.id != 3 && d.id != 5);
    let r = run(&MemorySource(clean), &e.db, &o).await.unwrap();
    assert!(!r.aborted_by_strict && r.report.committed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_batch_rolls_back_completely() {
    use qr_db_sqlite::import::{ImportBatch, ImportUser};
    let e = env().await;
    let now = chrono::Utc::now();
    let u = |id: i64, name: &str| ImportUser {
        source_id: id,
        username: name.into(),
        email: None,
        password_hash: "$2y$10$x".into(),
        role: Role::Member,
        created_at: now,
    };
    // Same username (case-insensitively) twice: the unique index refuses it.
    let batch = ImportBatch {
        users: vec![u(1, "dup"), u(2, "DUP")],
        qrcodes: vec![],
    };
    let err = e.db.import_batch(&batch, true).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err:?}");
    assert!(e.db.target_contents().await.unwrap().is_empty());
}

#[test]
fn php_generated_hashes_are_regenerated_when_php_is_available() {
    // Belt and braces: hash a fresh password with the local PHP (if any) and
    // check the Rust verifier accepts it.
    let Ok(out) = std::process::Command::new("php")
        .args([
            "-r",
            "echo password_hash('fresh pw \u{e9}', PASSWORD_DEFAULT);",
        ])
        .output()
    else {
        eprintln!("php not installed: skipping live hash generation");
        return;
    };
    let hash = String::from_utf8(out.stdout).unwrap();
    assert!(hash.starts_with("$2y$"));
    let v = qr_web::verify_password("fresh pw \u{e9}", &hash);
    assert!(v.valid && v.needs_rehash);
}

// ------------------------------------------------- real MySQL (optional)

/// Runs only when `QR_IMPORT_TEST_MYSQL_URL` points at a MySQL/MariaDB that
/// holds `tests/fixtures/php_schema.sql` + `php_fixture.sql` (prefix `qr_`).
/// The reader must return exactly the rows of `php_fixture.json`, and the
/// whole pipeline must import them.
#[tokio::test(flavor = "multi_thread")]
async fn mysql_reader_matches_the_fixture_when_a_server_is_available() {
    let Ok(url) = std::env::var("QR_IMPORT_TEST_MYSQL_URL") else {
        eprintln!("QR_IMPORT_TEST_MYSQL_URL not set: MySQL reader test SKIPPED");
        return;
    };
    use qr_import::mysql::MysqlSource;
    use qr_import::SourceReader;
    let src = MysqlSource::connect(&url, None).await.unwrap();
    assert_eq!(src.prefix(), "qr_", "auto-detected");
    let got = src.read_all().await.unwrap();
    let want = source_of(&fixture());
    assert_eq!(got.users, want.users);
    assert_eq!(got.dynamic, want.dynamic);
    assert_eq!(got.statics, want.statics);
    // Explicit prefix works too, a wrong one is a clear error.
    assert!(MysqlSource::connect(&url, Some("qr_")).await.is_ok());
    let wrong = MysqlSource::connect(&url, Some("zz_")).await.unwrap();
    assert!(wrong.read_all().await.is_err());

    let e = env().await;
    let r = run(&src, &e.db, &opts(true)).await.unwrap();
    assert_eq!(
        (
            r.report.users.imported,
            r.report.dynamic.imported,
            r.report.statics.imported
        ),
        (6, 4, 8)
    );
}

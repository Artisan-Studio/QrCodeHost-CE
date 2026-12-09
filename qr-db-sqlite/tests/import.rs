//! `SqliteBackend::import_batch`: explicit values honoured, rows readable
//! through the normal repositories, rollback on dry run / failure.

use chrono::{TimeZone, Utc};
use qr_core::*;
use qr_db_sqlite::import::*;
use qr_db_sqlite::SqliteBackend;
use url::Url;

fn user(id: i64, name: &str, role: Role) -> ImportUser {
    ImportUser {
        source_id: id,
        username: name.into(),
        email: (id == 2).then(|| "Two@Example.com".to_owned()),
        password_hash: "$2y$10$legacyhash".into(),
        role,
        created_at: Utc.with_ymd_and_hms(2024, 5, 6, 7, 8, 9).unwrap(),
    }
}

fn dynamic(src: i64, ident: &str, owner: Option<i64>, by: i64) -> ImportQrcode {
    ImportQrcode {
        source_table: SourceTable::Dynamic,
        source_id: src,
        owner_source_id: owner,
        created_by_source_id: Some(by),
        label: format!("dyn {src}"),
        render: RenderOptions {
            size_px: 300,
            ..RenderOptions::default()
        },
        kind: QrKind::Dynamic(Dynamic {
            identifier: Identifier(ident.into()),
            domain_id: None,
            target: Url::parse("https://example.com/a?b=1&c=2").unwrap(),
            state: QrState::Disabled,
            scan_count: 41,
        }),
        created_at: Utc.with_ymd_and_hms(2020, 1, 2, 3, 4, 5).unwrap(),
        updated_at: Utc.with_ymd_and_hms(2021, 2, 3, 4, 5, 6).unwrap(),
    }
}

fn stat(src: i64) -> ImportQrcode {
    ImportQrcode {
        source_table: SourceTable::Static,
        source_id: src,
        owner_source_id: None,
        created_by_source_id: Some(10),
        label: "stat".into(),
        render: RenderOptions::default(),
        kind: QrKind::Static(StaticContent::Text {
            text: "hello".into(),
        }),
        created_at: Utc.with_ymd_and_hms(2019, 1, 1, 0, 0, 0).unwrap(),
        updated_at: Utc.with_ymd_and_hms(2019, 1, 1, 0, 0, 0).unwrap(),
    }
}

fn batch() -> ImportBatch {
    ImportBatch {
        users: vec![user(10, "root", Role::Super), user(2, "two", Role::Member)],
        qrcodes: vec![dynamic(7, "Abc12", Some(2), 10), stat(7)],
    }
}

async fn db() -> SqliteBackend {
    SqliteBackend::connect_in_memory().await.unwrap()
}

#[tokio::test]
async fn commit_writes_rows_exactly_as_given() {
    let db = db().await;
    let out = db.import_batch(&batch(), true).await.unwrap();
    assert!(out.committed);
    assert_eq!(
        out.user_ids.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
        vec![10, 2]
    );
    let ctx = TenantContext {
        tenant_id: out.tenant_id,
        actor: UserId(0),
        role: Role::Super,
    };
    let u2 = UserRepository::get(&db, &ctx, out.user_ids[1].1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(u2.email.as_deref(), Some("Two@Example.com"));
    assert_eq!(u2.password_hash, "$2y$10$legacyhash");
    assert_eq!(
        u2.created_at,
        Utc.with_ymd_and_hms(2024, 5, 6, 7, 8, 9).unwrap()
    );
    // Login resolution is case-insensitive on username and email.
    assert!(db.find_by_login_identifier("TWO").await.unwrap().is_some());
    assert!(db
        .find_by_login_identifier("two@example.COM")
        .await
        .unwrap()
        .is_some());

    let (_, _, dyn_id) = out.qrcode_ids[0];
    let q = QrcodeRepository::get(&db, &ctx, dyn_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(q.owner_user_id, Some(out.user_ids[1].1));
    assert_eq!(q.created_by, out.user_ids[0].1);
    assert_eq!(
        q.created_at,
        Utc.with_ymd_and_hms(2020, 1, 2, 3, 4, 5).unwrap()
    );
    assert_eq!(
        q.updated_at,
        Utc.with_ymd_and_hms(2021, 2, 3, 4, 5, 6).unwrap()
    );
    assert_eq!(q.render.size_px, 300);
    let QrKind::Dynamic(d) = q.kind else { panic!() };
    assert_eq!(
        (d.scan_count, d.state, d.identifier.0.as_str()),
        (41, QrState::Disabled, "Abc12")
    );
    let (_, _, st_id) = out.qrcode_ids[1];
    let s = QrcodeRepository::get(&db, &ctx, st_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(s.kind, QrKind::Static(StaticContent::Text { ref text }) if text == "hello"));
    assert_eq!(
        db.target_contents().await.unwrap(),
        TargetContents {
            users: 2,
            qrcodes: 2
        }
    );
}

#[tokio::test]
async fn dry_run_rolls_back_but_reports_ids() {
    let db = db().await;
    let dry = db.import_batch(&batch(), false).await.unwrap();
    assert!(!dry.committed);
    assert!(db.target_contents().await.unwrap().is_empty());
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tenants")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    let real = db.import_batch(&batch(), true).await.unwrap();
    assert_eq!(dry.user_ids, real.user_ids);
    assert_eq!(dry.qrcode_ids, real.qrcode_ids);
}

#[tokio::test]
async fn refuses_a_non_empty_target() {
    let db = db().await;
    db.import_batch(&batch(), true).await.unwrap();
    let err = db.import_batch(&batch(), true).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(m) if m.contains("not empty")));
}

#[tokio::test]
async fn failures_roll_everything_back() {
    let db = db().await;
    // Duplicate identifier.
    let mut b = batch();
    b.qrcodes.push(dynamic(8, "Abc12", None, 10));
    let err = db.import_batch(&b, true).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(m) if m.contains("Abc12")));
    // Unknown owner / creator.
    let mut b = batch();
    b.qrcodes[0].owner_source_id = Some(999);
    assert!(matches!(
        db.import_batch(&b, true).await.unwrap_err(),
        Error::Invalid(_)
    ));
    let mut b = batch();
    b.qrcodes[0].created_by_source_id = Some(999);
    assert!(matches!(
        db.import_batch(&b, true).await.unwrap_err(),
        Error::Invalid(_)
    ));
    // Duplicate source user id (and a clashing username).
    let mut b = batch();
    b.users.push(user(10, "other", Role::Member));
    assert!(matches!(
        db.import_batch(&b, true).await.unwrap_err(),
        Error::Invalid(_)
    ));
    let mut b = batch();
    b.users.push(user(11, "ROOT", Role::Member));
    assert!(matches!(
        db.import_batch(&b, true).await.unwrap_err(),
        Error::Conflict(_)
    ));
    assert!(db.target_contents().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_batch_without_users_uses_creator_zero() {
    let db = db().await;
    let mut q = dynamic(1, "Zz9", None, 0);
    q.created_by_source_id = None;
    let out = db
        .import_batch(
            &ImportBatch {
                users: vec![],
                qrcodes: vec![q],
            },
            true,
        )
        .await
        .unwrap();
    let (by,): (i64,) = sqlx::query_as("SELECT created_by FROM qrcodes WHERE id = ?")
        .bind(out.qrcode_ids[0].2 .0)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(by, 0);
}

/// Upgrading a database created before 0002: existing remember-me series
/// are attributed to their user's tenant.
#[tokio::test]
async fn migration_0002_backfills_remember_tenant() {
    use qr_db_sqlite::{run_migrations, MIGRATIONS};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(
            SqliteConnectOptions::from_str("sqlite::memory:")
                .unwrap()
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let (v1, sql1) = MIGRATIONS[0];
    run_migrations(&pool, &[(v1, sql1)]).await.unwrap();
    for q in [
        "INSERT INTO tenants (id, slug, status, created_at) VALUES (7, 't7', 'active', 'x')",
        "INSERT INTO users (id, tenant_id, username, username_lc, password_hash, role, created_at) VALUES (3, 7, 'u', 'u', 'h', 'member', 'x')",
        "INSERT INTO remember_tokens (series_id, user_id, token_hash, expires_at) VALUES ('s1', 3, 'h', '2030-01-01T00:00:00Z')",
    ] {
        sqlx::query(q).execute(&pool).await.unwrap();
    }
    run_migrations(&pool, MIGRATIONS).await.unwrap();
    let t: (i64,) = sqlx::query_as("SELECT tenant_id FROM remember_tokens WHERE series_id = 's1'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(t.0, 7);
}

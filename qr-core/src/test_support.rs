//! Backend-agnostic repository conformance suite (feature `test-support`).
//!
//! A backend crate calls [`run_all`] with an empty, migrated database:
//!
//! ```ignore
//! let b = MyBackend::connect_in_memory().await?;
//! let other = b.create_tenant("other").await?;           // backend-specific
//! qr_core::test_support::run_all(&b, Some(other.id)).await;
//! ```
//!
//! `other_tenant` is the id of a SECOND, already-created tenant that has no
//! users yet; the suite creates its own users in it through
//! `UserRepository::create` (which only needs a `TenantContext` carrying that
//! tenant id). Pass `None` to skip the cross-tenant checks (CE backends
//! should still pass `Some`). Each test uses unique random names and only
//! compares counts relative to those names, so the tests are order-independent
//! and can share one database. Every function panics on failure.

use crate::*;
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use rand::Rng;
use url::Url;

/// Everything a full backend must implement.
pub trait Backend:
    TenantRepository
    + UserRepository
    + SessionRepository
    + RememberTokenRepository
    + QrcodeRepository
    + ResolverRepository
    + DomainRepository
    + AuthTokenRepository
{
}
impl<T> Backend for T where
    T: TenantRepository
        + UserRepository
        + SessionRepository
        + RememberTokenRepository
        + QrcodeRepository
        + ResolverRepository
        + DomainRepository
        + AuthTokenRepository
{
}

/// Runs the whole suite.
pub async fn run_all<B: Backend>(b: &B, other_tenant: Option<TenantId>) {
    tenant_ensure_default(b).await;
    users(b).await;
    sessions(b).await;
    remember_tokens(b).await;
    email_verification_and_auth_tokens(b).await;
    qrcode_create_get(b).await;
    qrcode_visibility(b).await;
    qrcode_list(b).await;
    qrcode_sort_owner_nulls(b).await;
    qrcode_update_delete(b).await;
    identifier_conflict(b).await;
    resolver_and_stats(b).await;
    tenant_notice_and_status(b).await;
    domains_and_host_resolving(b, other_tenant).await;
    scan_meta_and_salts(b, other_tenant).await;
    if let Some(t) = other_tenant {
        cross_tenant_isolation(b, t).await;
    }
}

// ---------------------------------------------------------------- helpers

fn uniq(prefix: &str) -> String {
    format!("{prefix}{:08x}", rand::thread_rng().gen::<u32>())
}

fn new_user_spec(name: &str, role: Role) -> NewUser {
    NewUser {
        username: name.to_owned(),
        email: Some(format!("{name}@example.test")),
        password_hash: "hash".into(),
        role,
    }
}

/// Creates a user in `tenant` (bootstrapping context has a throwaway actor)
/// and returns it with a ready-to-use context.
async fn mk_user<B: Backend>(b: &B, tenant: TenantId, role: Role) -> (User, TenantContext) {
    let boot = TenantContext {
        tenant_id: tenant,
        actor: UserId(0),
        role: Role::Super,
    };
    let u = UserRepository::create(b, &boot, new_user_spec(&uniq("u_"), role))
        .await
        .expect("create user");
    let ctx = TenantContext {
        tenant_id: tenant,
        actor: u.id,
        role,
    };
    (u, ctx)
}

async fn default_tenant<B: Backend>(b: &B) -> TenantId {
    b.ensure_default().await.expect("ensure_default").id
}

fn dynamic(label: &str, owner: Option<UserId>) -> NewQrcode {
    NewQrcode {
        owner_user_id: owner,
        label: label.to_owned(),
        render: RenderOptions::default(),
        kind: QrKind::Dynamic(Dynamic {
            identifier: Identifier::generate(),
            domain_id: None,
            target: Url::parse("https://example.test/a?x=1").unwrap(),
            state: QrState::Enabled,
            scan_count: 0,
        }),
    }
}

fn statik(label: &str, owner: Option<UserId>, text: &str) -> NewQrcode {
    NewQrcode {
        owner_user_id: owner,
        label: label.to_owned(),
        render: RenderOptions::default(),
        kind: QrKind::Static(StaticContent::Text {
            text: text.to_owned(),
        }),
    }
}

fn q_all(kind: KindFilter, search: &str) -> QrListQuery {
    QrListQuery {
        kind,
        search: Some(search.to_owned()),
        sort_by: QrSortBy::Id,
        sort_dir: SortDir::Asc,
        page: Pagination {
            page: 1,
            per_page: 100,
        },
    }
}

fn ident_of(q: &Qrcode) -> Identifier {
    match &q.kind {
        QrKind::Dynamic(d) => d.identifier.clone(),
        _ => panic!("expected dynamic"),
    }
}

fn at(y: i32, mo: u32, d: u32, h: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, 0, 0).unwrap()
}

// ------------------------------------------------------------------ tests

pub async fn tenant_ensure_default<B: Backend>(b: &B) {
    let a = b.ensure_default().await.unwrap();
    let c = b.ensure_default().await.unwrap();
    assert_eq!(a.id, c.id, "ensure_default must be idempotent");
    assert_eq!(a.slug, "default");
    assert_eq!(a.status, TenantStatus::Active);
    assert_eq!(
        TenantRepository::get(b, a.id).await.unwrap().unwrap().id,
        a.id
    );
    assert!(TenantRepository::get(b, TenantId(i64::MAX))
        .await
        .unwrap()
        .is_none());
}

/// Platform-level tenant switches and how the resolver reports them. Runs
/// on the default tenant and restores it afterwards.
pub async fn tenant_notice_and_status<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (_, ctx) = mk_user(b, t, Role::Super).await;
    let d = QrcodeRepository::create(b, &ctx, dynamic(&uniq("ntc_"), None))
        .await
        .unwrap();
    let ident = ident_of(&d);
    let r = b.resolve(None, &ident).await.unwrap().unwrap();
    assert_eq!(r.notice, ScanNotice::None);
    assert_eq!(r.tenant_status, TenantStatus::Active);

    for (set, want) in [
        (
            ScanNotice::Delay { seconds: 8 },
            ScanNotice::Delay { seconds: 8 },
        ),
        (
            ScanNotice::Delay { seconds: 9999 },
            ScanNotice::Delay {
                seconds: ScanNotice::MAX_DELAY_SECS,
            },
        ),
        (ScanNotice::Delay { seconds: 0 }, ScanNotice::None),
        (ScanNotice::ClickThrough, ScanNotice::ClickThrough),
    ] {
        b.set_scan_notice(t, set).await.unwrap();
        assert_eq!(
            TenantRepository::get(b, t)
                .await
                .unwrap()
                .unwrap()
                .scan_notice,
            want
        );
        assert_eq!(b.resolve(None, &ident).await.unwrap().unwrap().notice, want);
    }
    b.set_status(t, TenantStatus::Suspended).await.unwrap();
    assert_eq!(
        b.resolve(None, &ident)
            .await
            .unwrap()
            .unwrap()
            .tenant_status,
        TenantStatus::Suspended
    );
    assert!(matches!(
        b.set_scan_notice(TenantId(i64::MAX), ScanNotice::None)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        b.set_status(TenantId(i64::MAX), TenantStatus::Active).await,
        Err(Error::NotFound)
    ));
    // restore
    b.set_status(t, TenantStatus::Active).await.unwrap();
    b.set_scan_notice(t, ScanNotice::None).await.unwrap();
    QrcodeRepository::delete(b, &ctx, d.id).await.unwrap();
}

pub async fn users<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let boot = TenantContext {
        tenant_id: t,
        actor: UserId(0),
        role: Role::Super,
    };
    let name = uniq("Alice_");
    let u = UserRepository::create(
        b,
        &boot,
        NewUser {
            username: name.clone(),
            email: Some(format!("{name}@Example.Test")),
            password_hash: "h1".into(),
            role: Role::Admin,
        },
    )
    .await
    .unwrap();
    assert_eq!(u.tenant_id, t);
    assert_eq!(u.username, name);
    assert_eq!(u.role, Role::Admin);

    // Conflicts, case-insensitive, username and email.
    let dup_name = NewUser {
        username: name.to_uppercase(),
        email: None,
        password_hash: "x".into(),
        role: Role::Member,
    };
    assert!(matches!(
        UserRepository::create(b, &boot, dup_name).await,
        Err(Error::Conflict(_))
    ));
    let dup_email = NewUser {
        username: uniq("other_"),
        email: Some(format!("{name}@example.test").to_uppercase()),
        password_hash: "x".into(),
        role: Role::Member,
    };
    assert!(matches!(
        UserRepository::create(b, &boot, dup_email).await,
        Err(Error::Conflict(_))
    ));

    // Two users without email must not conflict.
    for _ in 0..2 {
        let nu = NewUser {
            username: uniq("noemail_"),
            email: None,
            password_hash: "x".into(),
            role: Role::Member,
        };
        UserRepository::create(b, &boot, nu).await.unwrap();
    }

    // Login lookup by either identifier, any case.
    let by_name = b
        .find_by_login_identifier(&name.to_lowercase())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_name.id, u.id);
    let by_email = b
        .find_by_login_identifier(&format!("{name}@example.test").to_uppercase())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_email.id, u.id);
    assert!(b
        .find_by_login_identifier(&uniq("missing_"))
        .await
        .unwrap()
        .is_none());
    assert!(b.find_by_login_identifier("").await.unwrap().is_none());

    // get / list_all.
    let ctx = TenantContext {
        tenant_id: t,
        actor: u.id,
        role: Role::Super,
    };
    assert_eq!(
        UserRepository::get(b, &ctx, u.id)
            .await
            .unwrap()
            .unwrap()
            .id,
        u.id
    );
    assert!(b.list_all(&ctx).await.unwrap().iter().any(|x| x.id == u.id));

    // list: search + sort + pagination (search term keeps it isolated).
    let tag = uniq("lst_");
    for n in ["c", "a", "b"] {
        let nu = NewUser {
            username: format!("{tag}{n}"),
            email: None,
            password_hash: "x".into(),
            role: Role::Member,
        };
        UserRepository::create(b, &boot, nu).await.unwrap();
    }
    let page = UserRepository::list(
        b,
        &ctx,
        &UserListQuery {
            search: Some(tag.to_uppercase()),
            sort_by: UserSortBy::Username,
            sort_dir: SortDir::Asc,
            page: Pagination {
                page: 1,
                per_page: 2,
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(page.total_pages, 2);
    assert_eq!(
        page.items
            .iter()
            .map(|x| x.username.clone())
            .collect::<Vec<_>>(),
        vec![format!("{tag}a"), format!("{tag}b")]
    );
    let page2 = UserRepository::list(
        b,
        &ctx,
        &UserListQuery {
            search: Some(tag.clone()),
            sort_by: UserSortBy::Username,
            sort_dir: SortDir::Desc,
            page: Pagination {
                page: 2,
                per_page: 2,
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].username, format!("{tag}a"));
    // LIKE wildcards in search are literal.
    let wild = UserRepository::list(
        b,
        &ctx,
        &UserListQuery {
            search: Some("%".into()),
            sort_by: UserSortBy::Id,
            sort_dir: SortDir::Asc,
            page: Pagination::default(),
        },
    )
    .await
    .unwrap();
    assert!(wild
        .items
        .iter()
        .all(|x| x.username.contains('%') || x.email.as_deref().is_some_and(|e| e.contains('%'))));

    // update: patch semantics.
    let upd = UserRepository::update(
        b,
        &ctx,
        u.id,
        UserPatch {
            password_hash: Some("h2".into()),
            role: Some(Role::Member),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(upd.password_hash, "h2");
    assert_eq!(upd.role, Role::Member);
    assert_eq!(upd.username, name);
    assert_eq!(upd.email, u.email, "untouched field stays");
    let cleared = UserRepository::update(
        b,
        &ctx,
        u.id,
        UserPatch {
            email: Some(None),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(cleared.email, None);
    assert!(b
        .find_by_login_identifier(&format!("{name}@example.test"))
        .await
        .unwrap()
        .is_none());
    // update to a taken username conflicts.
    let other = UserRepository::create(b, &boot, new_user_spec(&uniq("x_"), Role::Member))
        .await
        .unwrap();
    let r = UserRepository::update(
        b,
        &ctx,
        other.id,
        UserPatch {
            username: Some(name.to_uppercase()),
            ..Default::default()
        },
    )
    .await;
    assert!(matches!(r, Err(Error::Conflict(_))));
    assert!(matches!(
        UserRepository::update(b, &ctx, UserId(i64::MAX), UserPatch::default()).await,
        Err(Error::NotFound)
    ));

    // delete.
    UserRepository::delete(b, &ctx, other.id).await.unwrap();
    assert!(UserRepository::get(b, &ctx, other.id)
        .await
        .unwrap()
        .is_none());
    assert!(matches!(
        UserRepository::delete(b, &ctx, other.id).await,
        Err(Error::NotFound)
    ));
}

pub async fn sessions<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (u, _) = mk_user(b, t, Role::Member).await;
    let now = at(2030, 1, 1, 12);
    let mk = |h: &str, exp: DateTime<Utc>| Session {
        id_hash: h.to_owned(),
        user_id: u.id,
        tenant_id: t,
        csrf_token: "csrf".into(),
        created_at: now,
        last_seen_at: now,
        expires_at: exp,
    };
    let live = uniq("s_live_");
    let dead = uniq("s_dead_");
    let live2 = uniq("s_live2_");
    SessionRepository::create(b, &mk(&live, now + Duration::hours(1)))
        .await
        .unwrap();
    SessionRepository::create(b, &mk(&live2, now + Duration::hours(1)))
        .await
        .unwrap();
    SessionRepository::create(b, &mk(&dead, now + Duration::hours(1)))
        .await
        .unwrap();

    let s = b.get_by_hash(&live, now).await.unwrap().unwrap();
    assert_eq!(s.user_id, u.id);
    assert_eq!(s.tenant_id, t);
    assert_eq!(s.csrf_token, "csrf");
    assert!(b.get_by_hash("nope", now).await.unwrap().is_none());
    // Expiry is judged against the supplied `now`.
    assert!(b
        .get_by_hash(&live, now + Duration::hours(2))
        .await
        .unwrap()
        .is_none());
    // touch.
    let later = now + Duration::minutes(10);
    b.touch(&live, later).await.unwrap();
    assert_eq!(
        b.get_by_hash(&live, now)
            .await
            .unwrap()
            .unwrap()
            .last_seen_at,
        later
    );
    // delete single.
    SessionRepository::delete(b, &dead).await.unwrap();
    assert!(b.get_by_hash(&dead, now).await.unwrap().is_none());
    // purge_expired removes (at least) the sessions that are expired at `far`.
    let far = now + Duration::hours(3);
    let n = b.purge_expired(far).await.unwrap();
    assert!(
        n >= 2,
        "purge should remove the two remaining expired sessions"
    );
    assert!(b.get_by_hash(&live2, now).await.unwrap().is_none());
    // delete_all_for_user.
    let a = uniq("s_a_");
    let c = uniq("s_c_");
    SessionRepository::create(b, &mk(&a, far + Duration::hours(1)))
        .await
        .unwrap();
    SessionRepository::create(b, &mk(&c, far + Duration::hours(1)))
        .await
        .unwrap();
    b.delete_all_for_user(u.id).await.unwrap();
    assert!(b.get_by_hash(&a, far).await.unwrap().is_none());
    assert!(b.get_by_hash(&c, far).await.unwrap().is_none());
}

pub async fn remember_tokens<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (u, _) = mk_user(b, t, Role::Member).await;
    let exp = at(2030, 1, 1, 0);
    let series = uniq("ser_");
    let tok = RememberToken {
        series_id: series.clone(),
        tenant_id: t,
        user_id: u.id,
        token_hash: "h1".into(),
        expires_at: exp,
    };
    b.issue(&tok).await.unwrap();
    assert!(
        matches!(b.issue(&tok).await, Err(Error::Conflict(_))),
        "series is unique"
    );
    assert_eq!(b.get_by_series(&series).await.unwrap().unwrap(), tok);
    let exp2 = exp + Duration::days(30);
    b.rotate(&series, "h2", exp2).await.unwrap();
    let got = b.get_by_series(&series).await.unwrap().unwrap();
    assert_eq!(got.token_hash, "h2");
    assert_eq!(got.expires_at, exp2);
    assert!(matches!(
        b.rotate("missing-series", "x", exp).await,
        Err(Error::NotFound)
    ));
    b.revoke(&series).await.unwrap();
    assert!(b.get_by_series(&series).await.unwrap().is_none());
    b.revoke(&series).await.unwrap(); // idempotent
    let s1 = uniq("ser_");
    let s2 = uniq("ser_");
    for s in [&s1, &s2] {
        b.issue(&RememberToken {
            series_id: s.clone(),
            tenant_id: t,
            user_id: u.id,
            token_hash: "h".into(),
            expires_at: exp,
        })
        .await
        .unwrap();
    }
    b.revoke_all_for_user(u.id).await.unwrap();
    assert!(b.get_by_series(&s1).await.unwrap().is_none());
    assert!(b.get_by_series(&s2).await.unwrap().is_none());
}

pub async fn qrcode_create_get<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (u, ctx) = mk_user(b, t, Role::Super).await;
    let mut new = dynamic(&uniq("dyn_"), Some(u.id));
    new.render.size_px = 400;
    new.render.foreground = Rgb { r: 1, g: 2, b: 3 };
    new.render.format = ImageFormat::Svg;
    new.render.ecc = Ecc::H;
    let d = QrcodeRepository::create(b, &ctx, new.clone())
        .await
        .unwrap();
    assert_eq!(d.tenant_id, t);
    assert_eq!(d.owner_user_id, Some(u.id));
    assert_eq!(d.created_by, u.id);
    assert_eq!(d.label, new.label);
    assert_eq!(d.render, new.render);
    match (&d.kind, &new.kind) {
        (QrKind::Dynamic(a), QrKind::Dynamic(n)) => {
            assert_eq!(a.identifier, n.identifier);
            assert_eq!(a.target, n.target);
            assert_eq!(a.state, QrState::Enabled);
            assert_eq!(a.scan_count, 0);
            assert_eq!(a.domain_id, None);
        }
        _ => panic!("kind"),
    }
    assert_eq!(
        QrcodeRepository::get(b, &ctx, d.id).await.unwrap().unwrap(),
        d
    );

    let s = QrcodeRepository::create(b, &ctx, statik(&uniq("st_"), None, "héllo \"world\" 100%"))
        .await
        .unwrap();
    assert_eq!(s.owner_user_id, None);
    match &s.kind {
        QrKind::Static(c) => {
            assert_eq!(c.content_type(), "text");
            assert_eq!(c.payload(), "héllo \"world\" 100%");
        }
        _ => panic!("kind"),
    }
    assert_eq!(
        QrcodeRepository::get(b, &ctx, s.id).await.unwrap().unwrap(),
        s
    );
    assert!(QrcodeRepository::get(b, &ctx, QrcodeId(i64::MAX))
        .await
        .unwrap()
        .is_none());

    // Owner must belong to the tenant.
    let bad = dynamic(&uniq("bad_"), Some(UserId(i64::MAX)));
    assert!(matches!(
        QrcodeRepository::create(b, &ctx, bad).await,
        Err(Error::Invalid(_))
    ));
}

pub async fn qrcode_visibility<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (sup, sctx) = mk_user(b, t, Role::Super).await;
    let (adm, actx) = mk_user(b, t, Role::Admin).await;
    let (mem, mctx) = mk_user(b, t, Role::Member).await;
    let tag = uniq("vis_");
    let own_m = QrcodeRepository::create(b, &mctx, dynamic(&format!("{tag}m"), Some(mem.id)))
        .await
        .unwrap();
    let own_a = QrcodeRepository::create(b, &actx, statik(&format!("{tag}a"), Some(adm.id), "a"))
        .await
        .unwrap();
    let own_s = QrcodeRepository::create(b, &sctx, statik(&format!("{tag}s"), Some(sup.id), "s"))
        .await
        .unwrap();
    let shared = QrcodeRepository::create(b, &sctx, statik(&format!("{tag}shared"), None, "x"))
        .await
        .unwrap();
    // A member may not create a code owned by someone else.
    assert!(matches!(
        QrcodeRepository::create(b, &mctx, statik(&format!("{tag}x"), Some(adm.id), "x")).await,
        Err(Error::Forbidden)
    ));

    let ids = |p: Page<Qrcode>| p.items.into_iter().map(|q| q.id).collect::<Vec<_>>();
    let sup_static = ids(
        QrcodeRepository::list(b, &sctx, &q_all(KindFilter::Static, &tag))
            .await
            .unwrap(),
    );
    assert_eq!(
        sup_static,
        vec![own_a.id, own_s.id, shared.id],
        "super sees everything"
    );
    let adm_static = ids(
        QrcodeRepository::list(b, &actx, &q_all(KindFilter::Static, &tag))
            .await
            .unwrap(),
    );
    assert_eq!(adm_static, vec![own_a.id, shared.id]);
    let mem_static = ids(
        QrcodeRepository::list(b, &mctx, &q_all(KindFilter::Static, &tag))
            .await
            .unwrap(),
    );
    assert_eq!(mem_static, vec![shared.id]);
    let mem_dyn = ids(
        QrcodeRepository::list(b, &mctx, &q_all(KindFilter::Dynamic, &tag))
            .await
            .unwrap(),
    );
    assert_eq!(mem_dyn, vec![own_m.id]);
    let adm_dyn = ids(
        QrcodeRepository::list(b, &actx, &q_all(KindFilter::Dynamic, &tag))
            .await
            .unwrap(),
    );
    assert!(adm_dyn.is_empty());
    assert_eq!(
        QrcodeRepository::list(b, &actx, &q_all(KindFilter::Static, &tag))
            .await
            .unwrap()
            .total,
        2,
        "total honours visibility"
    );

    // get: invisible == None.
    assert!(QrcodeRepository::get(b, &mctx, own_a.id)
        .await
        .unwrap()
        .is_none());
    assert!(QrcodeRepository::get(b, &mctx, shared.id)
        .await
        .unwrap()
        .is_some());
    assert!(QrcodeRepository::get(b, &sctx, own_m.id)
        .await
        .unwrap()
        .is_some());

    // update/delete: Forbidden for other's code (the PHP edit-skips-ownership bug).
    let patch = QrcodePatch {
        label: Some("hijack".into()),
        ..Default::default()
    };
    assert!(matches!(
        QrcodeRepository::update(b, &mctx, own_a.id, patch.clone()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        QrcodeRepository::update(b, &actx, own_m.id, patch.clone()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        QrcodeRepository::delete(b, &mctx, own_s.id).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        QrcodeRepository::update(b, &mctx, QrcodeId(i64::MAX), patch.clone()).await,
        Err(Error::NotFound)
    ));
    // Allowed: own, shared (anyone), super anything.
    QrcodeRepository::update(
        b,
        &mctx,
        shared.id,
        QrcodePatch {
            label: Some(format!("{tag}shared2")),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    QrcodeRepository::update(b, &sctx, own_m.id, patch)
        .await
        .unwrap();
    // A member may not hand a code to someone else.
    assert!(matches!(
        QrcodeRepository::update(
            b,
            &mctx,
            shared.id,
            QrcodePatch {
                owner_user_id: Some(Some(adm.id)),
                ..Default::default()
            }
        )
        .await,
        Err(Error::Forbidden)
    ));
    QrcodeRepository::delete(b, &mctx, shared.id).await.unwrap();
    QrcodeRepository::delete(b, &sctx, own_a.id).await.unwrap();
    // Still there for the right people.
    assert!(QrcodeRepository::get(b, &sctx, own_s.id)
        .await
        .unwrap()
        .is_some());
}

pub async fn qrcode_list<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (_, ctx) = mk_user(b, t, Role::Super).await;
    let tag = uniq("lst_");
    let mut ids = vec![];
    for n in ["Cherry", "apple", "Banana", "d_ate", "e%ven"] {
        let q = QrcodeRepository::create(b, &ctx, statik(&format!("{tag}{n}"), None, "t"))
            .await
            .unwrap();
        ids.push(q.id);
    }
    let dyn_q = QrcodeRepository::create(b, &ctx, dynamic(&format!("{tag}dyn"), None))
        .await
        .unwrap();

    let mut q = q_all(KindFilter::Static, &tag);
    let p = QrcodeRepository::list(b, &ctx, &q).await.unwrap();
    assert_eq!(p.total, 5, "kind filter excludes dynamic");
    assert_eq!(p.items.iter().map(|x| x.id).collect::<Vec<_>>(), ids);

    // Sorting.
    q.sort_by = QrSortBy::Label;
    q.sort_dir = SortDir::Asc;
    let labels: Vec<String> = QrcodeRepository::list(b, &ctx, &q)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|x| x.label)
        .collect();
    let want: Vec<String> = ["apple", "Banana", "Cherry", "d_ate", "e%ven"]
        .iter()
        .map(|n| format!("{tag}{n}"))
        .collect();
    assert_eq!(labels, want, "label sort is case-insensitive");
    q.sort_dir = SortDir::Desc;
    let mut rev = want.clone();
    rev.reverse();
    let labels: Vec<String> = QrcodeRepository::list(b, &ctx, &q)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|x| x.label)
        .collect();
    assert_eq!(labels, rev);
    for by in [
        QrSortBy::Id,
        QrSortBy::CreatedAt,
        QrSortBy::UpdatedAt,
        QrSortBy::ScanCount,
    ] {
        q.sort_by = by;
        assert_eq!(QrcodeRepository::list(b, &ctx, &q).await.unwrap().total, 5);
    }

    // Pagination.
    let mut q = q_all(KindFilter::Static, &tag);
    q.page = Pagination {
        page: 3,
        per_page: 2,
    };
    let p = QrcodeRepository::list(b, &ctx, &q).await.unwrap();
    assert_eq!(
        (p.total, p.total_pages, p.page, p.items.len()),
        (5, 3, 3, 1)
    );
    assert_eq!(p.items[0].id, ids[4]);
    q.page = Pagination {
        page: 9,
        per_page: 2,
    };
    assert!(QrcodeRepository::list(b, &ctx, &q)
        .await
        .unwrap()
        .items
        .is_empty());

    // Search: case-insensitive; wildcards literal.
    let q = q_all(KindFilter::Static, &format!("{}APPLE", tag.to_uppercase()));
    assert_eq!(QrcodeRepository::list(b, &ctx, &q).await.unwrap().total, 1);
    let q = q_all(KindFilter::Static, &format!("{tag}e%"));
    assert_eq!(
        QrcodeRepository::list(b, &ctx, &q).await.unwrap().total,
        1,
        "% is literal"
    );
    let q = q_all(KindFilter::Static, &format!("{tag}d_"));
    assert_eq!(
        QrcodeRepository::list(b, &ctx, &q).await.unwrap().total,
        1,
        "_ is literal"
    );
    let q = q_all(KindFilter::Static, "'; DROP TABLE qrcodes; --");
    assert_eq!(QrcodeRepository::list(b, &ctx, &q).await.unwrap().total, 0);
    let mut q = q_all(KindFilter::Static, &tag);
    q.search = None;
    assert!(QrcodeRepository::list(b, &ctx, &q).await.unwrap().total >= 5);
    // Dynamic list.
    let q = q_all(KindFilter::Dynamic, &tag);
    let p = QrcodeRepository::list(b, &ctx, &q).await.unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].id, dyn_q.id);
    // Dynamic search also matches the identifier.
    let q = q_all(KindFilter::Dynamic, &ident_of(&dyn_q).0);
    assert_eq!(
        QrcodeRepository::list(b, &ctx, &q)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
}

pub async fn qrcode_update_delete<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (u, ctx) = mk_user(b, t, Role::Super).await;
    let (u2, _) = mk_user(b, t, Role::Member).await;
    let d = QrcodeRepository::create(b, &ctx, dynamic(&uniq("upd_"), Some(u.id)))
        .await
        .unwrap();
    let ident = ident_of(&d);

    // Empty patch changes nothing but keeps the row.
    let same = QrcodeRepository::update(b, &ctx, d.id, QrcodePatch::default())
        .await
        .unwrap();
    assert_eq!(same.label, d.label);
    assert_eq!(same.owner_user_id, d.owner_user_id);
    assert_eq!(same.kind, d.kind);

    let new_target = Url::parse("https://example.test/new").unwrap();
    let mut render = d.render;
    render.size_px = 777;
    let upd = QrcodeRepository::update(
        b,
        &ctx,
        d.id,
        QrcodePatch {
            label: Some("renamed".into()),
            owner_user_id: Some(Some(u2.id)),
            render: Some(render),
            target: Some(new_target.clone()),
            state: Some(QrState::Disabled),
            static_content: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(upd.label, "renamed");
    assert_eq!(upd.owner_user_id, Some(u2.id));
    assert_eq!(upd.render.size_px, 777);
    assert!(upd.updated_at >= d.updated_at);
    assert_eq!(upd.created_at, d.created_at);
    match &upd.kind {
        QrKind::Dynamic(x) => {
            assert_eq!(x.target, new_target);
            assert_eq!(x.state, QrState::Disabled);
            assert_eq!(x.identifier, ident, "identifier is stable across edits");
        }
        _ => panic!(),
    }
    // Some(None) clears the owner.
    let cleared = QrcodeRepository::update(
        b,
        &ctx,
        d.id,
        QrcodePatch {
            owner_user_id: Some(None),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(cleared.owner_user_id, None);
    // Owner outside tenant / nonexistent is rejected.
    assert!(matches!(
        QrcodeRepository::update(
            b,
            &ctx,
            d.id,
            QrcodePatch {
                owner_user_id: Some(Some(UserId(i64::MAX))),
                ..Default::default()
            }
        )
        .await,
        Err(Error::Invalid(_))
    ));
    // Kind mismatches.
    assert!(matches!(
        QrcodeRepository::update(
            b,
            &ctx,
            d.id,
            QrcodePatch {
                static_content: Some(StaticContent::Text { text: "x".into() }),
                ..Default::default()
            }
        )
        .await,
        Err(Error::Invalid(_))
    ));
    let s = QrcodeRepository::create(b, &ctx, statik(&uniq("upds_"), None, "old"))
        .await
        .unwrap();
    assert!(matches!(
        QrcodeRepository::update(
            b,
            &ctx,
            s.id,
            QrcodePatch {
                state: Some(QrState::Disabled),
                ..Default::default()
            }
        )
        .await,
        Err(Error::Invalid(_))
    ));
    let s2 = QrcodeRepository::update(
        b,
        &ctx,
        s.id,
        QrcodePatch {
            static_content: Some(StaticContent::Text { text: "new".into() }),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(matches!(&s2.kind, QrKind::Static(c) if c.payload() == "new"));

    // Delete; scans of the code go with it.
    b.record_scan(d.id, t, Utc::now(), &ScanMeta::default())
        .await
        .unwrap();
    QrcodeRepository::delete(b, &ctx, d.id).await.unwrap();
    assert!(QrcodeRepository::get(b, &ctx, d.id)
        .await
        .unwrap()
        .is_none());
    assert!(b.resolve(None, &ident).await.unwrap().is_none());
    assert!(matches!(
        QrcodeRepository::delete(b, &ctx, d.id).await,
        Err(Error::NotFound)
    ));
    QrcodeRepository::delete(b, &ctx, s.id).await.unwrap();

    // Deleting a user un-owns their codes instead of deleting them.
    let (v, vctx) = mk_user(b, t, Role::Member).await;
    let owned = QrcodeRepository::create(b, &vctx, statik(&uniq("own_"), Some(v.id), "o"))
        .await
        .unwrap();
    UserRepository::delete(b, &ctx, v.id).await.unwrap();
    let after = QrcodeRepository::get(b, &ctx, owned.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.owner_user_id, None);
}

pub async fn identifier_conflict<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (_, ctx) = mk_user(b, t, Role::Super).await;
    let a = dynamic(&uniq("id1_"), None);
    let mut c = dynamic(&uniq("id2_"), None);
    c.kind = a.kind.clone();
    QrcodeRepository::create(b, &ctx, a).await.unwrap();
    assert!(matches!(
        QrcodeRepository::create(b, &ctx, c.clone()).await,
        Err(Error::Conflict(_))
    ));
    // The failed create must not leave a partial row behind.
    let p = QrcodeRepository::list(b, &ctx, &q_all(KindFilter::Dynamic, &c.label))
        .await
        .unwrap();
    assert_eq!(p.total, 0);
}

pub async fn resolver_and_stats<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (_, ctx) = mk_user(b, t, Role::Super).await;
    let today = NaiveDate::from_ymd_opt(2031, 6, 15).unwrap();
    let before = QrcodeRepository::stats(b, &ctx, today).await.unwrap();
    assert_eq!(before.last_7_days.len(), 7);
    assert_eq!(before.last_7_days[6].day, today);
    assert_eq!(before.last_7_days[0].day, today - Duration::days(6));
    assert!(before.last_7_days.windows(2).all(|w| w[0].day < w[1].day));

    let d = QrcodeRepository::create(b, &ctx, dynamic(&uniq("res_"), None))
        .await
        .unwrap();
    let s = QrcodeRepository::create(b, &ctx, statik(&uniq("res_s_"), None, "t"))
        .await
        .unwrap();
    let ident = ident_of(&d);

    let r = b.resolve(None, &ident).await.unwrap().unwrap();
    assert_eq!(r.qrcode_id, d.id);
    assert_eq!(r.tenant_id, t);
    assert_eq!(r.state, QrState::Enabled);
    assert_eq!(r.target.as_str(), "https://example.test/a?x=1");
    // CE ignores host.
    assert_eq!(
        b.resolve(Some("anything.example"), &ident)
            .await
            .unwrap()
            .unwrap()
            .qrcode_id,
        d.id
    );
    assert!(b
        .resolve(None, &Identifier("doesnotexist".into()))
        .await
        .unwrap()
        .is_none());
    // Static codes never resolve.
    assert!(b
        .resolve(None, &Identifier(uniq("zz")))
        .await
        .unwrap()
        .is_none());

    // Disabled state is reported, not hidden.
    QrcodeRepository::update(
        b,
        &ctx,
        d.id,
        QrcodePatch {
            state: Some(QrState::Disabled),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        b.resolve(None, &ident).await.unwrap().unwrap().state,
        QrState::Disabled
    );

    // record_scan: counter + event.
    for h in [10, 11] {
        b.record_scan(
            d.id,
            t,
            Utc.with_ymd_and_hms(2031, 6, 15, h, 0, 0).unwrap(),
            &ScanMeta::default(),
        )
        .await
        .unwrap();
    }
    b.record_scan(
        d.id,
        t,
        Utc.with_ymd_and_hms(2031, 6, 12, 1, 0, 0).unwrap(),
        &ScanMeta::default(),
    )
    .await
    .unwrap();
    b.record_scan(
        d.id,
        t,
        Utc.with_ymd_and_hms(2031, 6, 1, 1, 0, 0).unwrap(),
        &ScanMeta::default(),
    )
    .await
    .unwrap(); // outside window
    let got = QrcodeRepository::get(b, &ctx, d.id).await.unwrap().unwrap();
    assert!(matches!(&got.kind, QrKind::Dynamic(x) if x.scan_count == 4));
    // Unknown code / wrong tenant / static code: NotFound, nothing recorded.
    assert!(matches!(
        b.record_scan(QrcodeId(i64::MAX), t, Utc::now(), &ScanMeta::default())
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        b.record_scan(d.id, TenantId(i64::MAX), Utc::now(), &ScanMeta::default())
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        b.record_scan(s.id, t, Utc::now(), &ScanMeta::default())
            .await,
        Err(Error::NotFound)
    ));

    let after = QrcodeRepository::stats(b, &ctx, today).await.unwrap();
    assert_eq!(after.total, before.total + 2);
    assert_eq!(after.dynamic, before.dynamic + 1);
    assert_eq!(after.r#static, before.r#static + 1);
    assert_eq!(after.total_scans, before.total_scans + 4);
    assert_eq!(after.last_7_days.len(), 7);
    // Window is 2031-06-09..=2031-06-15 (created_at is "now", normally outside it).
    let day = |st: &DashboardStats, d: u32| {
        st.last_7_days
            .iter()
            .find(|x| x.day.to_string() == format!("2031-06-{d:02}"))
            .unwrap()
            .scans
    };
    assert_eq!(day(&after, 15), day(&before, 15) + 2);
    assert_eq!(day(&after, 12), day(&before, 12) + 1);
    let total_window = |st: &DashboardStats| st.last_7_days.iter().map(|x| x.scans).sum::<u64>();
    assert_eq!(
        total_window(&after),
        total_window(&before) + 3,
        "scan outside window excluded"
    );
    // Created-today counts: use today = the actual date.
    let real_today = Utc::now().date_naive();
    let s0 = QrcodeRepository::stats(b, &ctx, real_today).await.unwrap();
    QrcodeRepository::create(b, &ctx, dynamic(&uniq("st_d_"), None))
        .await
        .unwrap();
    QrcodeRepository::create(b, &ctx, statik(&uniq("st_s_"), None, "t"))
        .await
        .unwrap();
    let s1 = QrcodeRepository::stats(b, &ctx, real_today).await.unwrap();
    // (A midnight rollover mid-test could flake this; the window still contains both days.)
    let created = |st: &DashboardStats| {
        st.last_7_days
            .iter()
            .map(|x| (x.dynamic_created, x.static_created))
            .fold((0, 0), |a, x| (a.0 + x.0, a.1 + x.1))
    };
    assert_eq!(created(&s1).0, created(&s0).0 + 1);
    assert_eq!(created(&s1).1, created(&s0).1 + 1);

    // Visibility applies to stats: a member does not count a super's private codes.
    let (sup, sctx) = mk_user(b, t, Role::Super).await;
    let (_, mctx) = mk_user(b, t, Role::Member).await;
    let m0 = QrcodeRepository::stats(b, &mctx, real_today).await.unwrap();
    QrcodeRepository::create(b, &sctx, statik(&uniq("priv_"), Some(sup.id), "p"))
        .await
        .unwrap();
    let m1 = QrcodeRepository::stats(b, &mctx, real_today).await.unwrap();
    assert_eq!(m0.total, m1.total);
}

/// `other` must be a second existing tenant (see module docs).
pub async fn cross_tenant_isolation<B: Backend>(b: &B, other: TenantId) {
    let t = default_tenant(b).await;
    assert_ne!(t, other);
    let (_, ctx_a) = mk_user(b, t, Role::Super).await;
    let (ub, ctx_b) = mk_user(b, other, Role::Super).await;
    let tag = uniq("xt_");
    let qa = QrcodeRepository::create(b, &ctx_a, dynamic(&format!("{tag}a"), None))
        .await
        .unwrap();
    let qb = QrcodeRepository::create(b, &ctx_b, statik(&format!("{tag}b"), None, "b"))
        .await
        .unwrap();
    assert_eq!(qb.tenant_id, other);

    // Even a Super of tenant B cannot see or touch tenant A's rows.
    assert!(QrcodeRepository::get(b, &ctx_b, qa.id)
        .await
        .unwrap()
        .is_none());
    assert!(QrcodeRepository::get(b, &ctx_a, qb.id)
        .await
        .unwrap()
        .is_none());
    let patch = QrcodePatch {
        label: Some("x".into()),
        ..Default::default()
    };
    assert!(matches!(
        QrcodeRepository::update(b, &ctx_b, qa.id, patch).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        QrcodeRepository::delete(b, &ctx_b, qa.id).await,
        Err(Error::NotFound)
    ));
    assert_eq!(
        QrcodeRepository::list(b, &ctx_b, &q_all(KindFilter::Dynamic, &tag))
            .await
            .unwrap()
            .total,
        0
    );
    assert_eq!(
        QrcodeRepository::list(b, &ctx_b, &q_all(KindFilter::Static, &tag))
            .await
            .unwrap()
            .total,
        1
    );
    assert_eq!(
        QrcodeRepository::list(b, &ctx_a, &q_all(KindFilter::Static, &tag))
            .await
            .unwrap()
            .total,
        0
    );
    // Users are scoped too.
    assert!(UserRepository::get(b, &ctx_a, ub.id)
        .await
        .unwrap()
        .is_none());
    assert!(b
        .list_all(&ctx_a)
        .await
        .unwrap()
        .iter()
        .all(|u| u.tenant_id == t));
    assert!(b
        .list_all(&ctx_b)
        .await
        .unwrap()
        .iter()
        .all(|u| u.tenant_id == other));
    assert!(matches!(
        UserRepository::delete(b, &ctx_a, ub.id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        UserRepository::update(b, &ctx_a, ub.id, UserPatch::default()).await,
        Err(Error::NotFound)
    ));
    // Cannot assign an owner from another tenant.
    let cross_owner = QrcodePatch {
        owner_user_id: Some(Some(ub.id)),
        ..Default::default()
    };
    assert!(matches!(
        QrcodeRepository::update(b, &ctx_a, qa.id, cross_owner).await,
        Err(Error::Invalid(_))
    ));
    // Scans must name the owning tenant.
    assert!(matches!(
        b.record_scan(qa.id, other, Utc::now(), &ScanMeta::default())
            .await,
        Err(Error::NotFound)
    ));
    // Stats are per tenant.
    let today = Utc::now().date_naive();
    let sb = QrcodeRepository::stats(b, &ctx_b, today).await.unwrap();
    assert_eq!(sb.dynamic, 0);
    assert_eq!(sb.total, sb.r#static);
}

fn new_domain(owner: UserId, fqdn: &str) -> NewDomain {
    NewDomain {
        owner_user_id: owner,
        fqdn: fqdn.to_owned(),
        kind: DomainKind::Custom,
        verification_txt: "qrhost-verify=abc".into(),
    }
}

fn parked(label: &str, domain: DomainId) -> NewQrcode {
    let mut n = dynamic(label, None);
    if let QrKind::Dynamic(d) = &mut n.kind {
        d.domain_id = Some(domain);
    }
    n
}

pub async fn domains_and_host_resolving<B: Backend>(b: &B, other_tenant: Option<TenantId>) {
    let t = default_tenant(b).await;
    let (owner, ctx) = mk_user(b, t, Role::Super).await;
    let name = uniq("go");
    let fqdn = format!("{name}.example.test");

    // Create: normalized, pending, unverified.
    let dom = DomainRepository::create(
        b,
        &ctx,
        new_domain(owner.id, &format!(" {}. ", fqdn.to_uppercase())),
    )
    .await
    .unwrap();
    assert_eq!(dom.fqdn, fqdn);
    assert_eq!(dom.tenant_id, t);
    assert_eq!(dom.owner_user_id, owner.id);
    assert_eq!(dom.status, DomainStatus::Pending);
    assert_eq!(dom.verified_at, None);
    assert_eq!(
        DomainRepository::get(b, &ctx, dom.id)
            .await
            .unwrap()
            .as_ref(),
        Some(&dom)
    );
    assert!(DomainRepository::list(b, &ctx)
        .await
        .unwrap()
        .contains(&dom));

    // Validation, ownership, uniqueness.
    assert!(matches!(
        DomainRepository::create(b, &ctx, new_domain(owner.id, "not a host")).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        DomainRepository::create(
            b,
            &ctx,
            new_domain(UserId(i64::MAX - 7), &format!("x.{fqdn}"))
        )
        .await,
        Err(Error::Invalid(_))
    ));
    let (_, member_ctx) = mk_user(b, t, Role::Member).await;
    assert!(matches!(
        DomainRepository::create(b, &member_ctx, new_domain(owner.id, &format!("m.{fqdn}"))).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        DomainRepository::create(b, &ctx, new_domain(owner.id, &fqdn)).await,
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        DomainRepository::set_domain_status(
            b,
            DomainId(i64::MAX - 7),
            DomainStatus::Active,
            at(2031, 1, 1, 0)
        )
        .await,
        Err(Error::NotFound)
    ));

    // A code parked on it, and a default-namespace code.
    let code = QrcodeRepository::create(b, &ctx, parked(&uniq("dom_"), dom.id))
        .await
        .unwrap();
    let ident = ident_of(&code);
    let plain = QrcodeRepository::create(b, &ctx, dynamic(&uniq("dom_plain_"), None))
        .await
        .unwrap();
    let plain_ident = ident_of(&plain);

    // Not active yet: its host is just another unknown host.
    assert!(b.resolve(Some(&fqdn), &ident).await.unwrap().is_none());
    assert!(b.resolve(None, &ident).await.unwrap().is_none());
    assert!(b
        .resolve(Some(&fqdn), &plain_ident)
        .await
        .unwrap()
        .is_some());

    // Not active yet: the pre-tenant host lookup finds nothing.
    assert!(DomainRepository::find_active_by_fqdn(b, &fqdn)
        .await
        .unwrap()
        .is_none());

    // Active: the domain serves its codes only; default host doesn't.
    let when = at(2031, 2, 3, 4);
    DomainRepository::set_domain_status(b, dom.id, DomainStatus::Active, when)
        .await
        .unwrap();
    let got = DomainRepository::get(b, &ctx, dom.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.status, DomainStatus::Active);
    assert_eq!(got.verified_at, Some(when));
    let r = b
        .resolve(Some(&fqdn.to_uppercase()), &ident)
        .await
        .unwrap()
        .expect("active domain resolves its code");
    assert_eq!(r.qrcode_id, code.id);
    assert_eq!(r.tenant_id, t);
    assert!(b.resolve(None, &ident).await.unwrap().is_none());
    assert!(b
        .resolve(Some("unknown.example"), &ident)
        .await
        .unwrap()
        .is_none());
    assert!(b
        .resolve(Some(&fqdn), &plain_ident)
        .await
        .unwrap()
        .is_none());
    assert!(b
        .resolve(Some("unknown.example"), &plain_ident)
        .await
        .unwrap()
        .is_some());

    // The pre-tenant lookup: normalized, active only, tenant-agnostic.
    let found = DomainRepository::find_active_by_fqdn(b, &format!(" {}. ", fqdn.to_uppercase()))
        .await
        .unwrap()
        .expect("active domain found by fqdn");
    assert_eq!(
        (found.id, found.tenant_id, found.fqdn.as_str()),
        (dom.id, t, fqdn.as_str())
    );
    assert!(DomainRepository::find_active_by_fqdn(b, "unknown.example")
        .await
        .unwrap()
        .is_none());
    assert!(DomainRepository::find_active_by_fqdn(b, "not a host")
        .await
        .unwrap()
        .is_none());

    // Re-verification keeps the first verified_at.
    DomainRepository::set_domain_status(b, dom.id, DomainStatus::Verifying, at(2031, 3, 1, 0))
        .await
        .unwrap();
    DomainRepository::set_domain_status(b, dom.id, DomainStatus::Active, at(2031, 3, 2, 0))
        .await
        .unwrap();
    let got = DomainRepository::get(b, &ctx, dom.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.verified_at, Some(when));

    // Removed: stops serving, can't take new codes, fqdn is free again.
    DomainRepository::set_domain_status(b, dom.id, DomainStatus::Removed, at(2031, 4, 1, 0))
        .await
        .unwrap();
    assert!(b.resolve(Some(&fqdn), &ident).await.unwrap().is_none());
    assert!(matches!(
        QrcodeRepository::create(b, &ctx, parked(&uniq("dom_"), dom.id)).await,
        Err(Error::Invalid(_))
    ));
    assert!(DomainRepository::find_active_by_fqdn(b, &fqdn)
        .await
        .unwrap()
        .is_none());
    let again = DomainRepository::create(b, &ctx, new_domain(owner.id, &fqdn))
        .await
        .unwrap();
    assert_ne!(again.id, dom.id);
    let list = DomainRepository::list(b, &ctx).await.unwrap();
    assert!(list
        .iter()
        .any(|d| d.id == dom.id && d.status == DomainStatus::Removed));

    // Other tenants: can't see it, can't claim it, can't park on it.
    if let Some(o) = other_tenant {
        let (o_user, o_ctx) = mk_user(b, o, Role::Super).await;
        assert!(DomainRepository::get(b, &o_ctx, again.id)
            .await
            .unwrap()
            .is_none());
        assert!(!DomainRepository::list(b, &o_ctx)
            .await
            .unwrap()
            .iter()
            .any(|d| d.tenant_id == t));
        assert!(matches!(
            DomainRepository::create(b, &o_ctx, new_domain(o_user.id, &fqdn)).await,
            Err(Error::Conflict(_))
        ));
        assert!(matches!(
            QrcodeRepository::create(b, &o_ctx, parked(&uniq("dom_x_"), again.id)).await,
            Err(Error::Invalid(_))
        ));
    }
}

pub async fn scan_meta_and_salts<B: Backend>(b: &B, other_tenant: Option<TenantId>) {
    let t = default_tenant(b).await;
    let (_, ctx) = mk_user(b, t, Role::Super).await;
    let d = QrcodeRepository::create(b, &ctx, dynamic(&uniq("meta_"), None))
        .await
        .unwrap();
    let full = ScanMeta {
        device: Some(DeviceClass::Mobile),
        os: Some(Os::Ios),
        country: Country::parse("nz"),
        visitor: Some("00112233445566778899aabbccddeeff".into()),
    };
    b.record_scan(d.id, t, at(2031, 7, 1, 9), &full)
        .await
        .unwrap();
    b.record_scan(d.id, t, at(2031, 7, 1, 10), &ScanMeta::default())
        .await
        .unwrap();
    let ev = b.recent_scans(&ctx, d.id, 10).await.unwrap();
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0].scanned_at, at(2031, 7, 1, 10), "newest first");
    assert_eq!(ev[0].meta, ScanMeta::default());
    assert_eq!(ev[1].meta, full);
    assert!(ev.iter().all(|e| e.qrcode_id == d.id));
    assert_eq!(b.recent_scans(&ctx, d.id, 1).await.unwrap().len(), 1);
    assert!(matches!(
        b.recent_scans(&ctx, QrcodeId(i64::MAX), 10).await,
        Err(Error::NotFound)
    ));
    // Members see scans only of codes they can see.
    let (_, member) = mk_user(b, t, Role::Member).await;
    let (owner, owner_ctx) = mk_user(b, t, Role::Member).await;
    let private =
        QrcodeRepository::create(b, &owner_ctx, dynamic(&uniq("meta_p_"), Some(owner.id)))
            .await
            .unwrap();
    assert!(b
        .recent_scans(&owner_ctx, private.id, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        b.recent_scans(&member, private.id, 10).await,
        Err(Error::NotFound)
    ));
    if let Some(o) = other_tenant {
        let (_, o_ctx) = mk_user(b, o, Role::Super).await;
        assert!(matches!(
            b.recent_scans(&o_ctx, d.id, 10).await,
            Err(Error::NotFound)
        ));
    }

    // Salts: first candidate wins for a day; old days are deleted.
    let day = NaiveDate::from_ymd_opt(2031, 7, 1).unwrap();
    let s1 = b.daily_salt(day, [1; 32]).await.unwrap();
    assert_eq!(b.daily_salt(day, [2; 32]).await.unwrap(), s1);
    let next = day + Duration::days(1);
    let s2 = b.daily_salt(next, [3; 32]).await.unwrap();
    assert_ne!(s1, s2);
    // Yesterday's salt survives one more day (late scans near midnight)...
    assert_eq!(b.daily_salt(day, [4; 32]).await.unwrap(), s1);
    // ...but is gone once two days have passed.
    b.daily_salt(day + Duration::days(2), [5; 32])
        .await
        .unwrap();
    assert_eq!(b.daily_salt(day, [6; 32]).await.unwrap(), [6; 32]);
}

/// Sorting by owner puts unowned codes first ascending and last descending
/// (NULL is the smallest value), on every backend. Postgres sorts NULLs the
/// other way by default, so this pins the contract the UI relies on.
pub async fn qrcode_sort_owner_nulls<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let (_, ctx) = mk_user(b, t, Role::Super).await;
    let (low, _) = mk_user(b, t, Role::Member).await;
    let (high, _) = mk_user(b, t, Role::Member).await;
    let tag = uniq("own_");
    let mut made = Vec::new();
    for (name, owner) in [("c", Some(high.id)), ("a", None), ("b", Some(low.id))] {
        let q = QrcodeRepository::create(b, &ctx, dynamic(&format!("{tag}{name}"), owner))
            .await
            .unwrap();
        made.push((name, q.id));
    }
    let ids = |names: &[&str]| -> Vec<QrcodeId> {
        names
            .iter()
            .map(|n| made.iter().find(|(m, _)| m == n).unwrap().1)
            .collect()
    };
    async fn owner_sorted<B: Backend>(
        b: &B,
        ctx: &TenantContext,
        tag: &str,
        dir: SortDir,
    ) -> Vec<QrcodeId> {
        let mut q = q_all(KindFilter::Dynamic, tag);
        q.sort_by = QrSortBy::Owner;
        q.sort_dir = dir;
        let page = QrcodeRepository::list(b, ctx, &q).await.unwrap();
        page.items.iter().map(|q| q.id).collect()
    }
    let asc = owner_sorted(b, &ctx, &tag, SortDir::Asc).await;
    // `low` was created before `high`, so has the smaller user id.
    assert_eq!(asc, ids(&["a", "b", "c"]), "unowned first when ascending");
    let desc = owner_sorted(b, &ctx, &tag, SortDir::Desc).await;
    assert_eq!(desc, ids(&["c", "b", "a"]), "unowned last when descending");
}

/// Email lookup, verification stamps, and single-use expiring tokens.
pub async fn email_verification_and_auth_tokens<B: Backend>(b: &B) {
    let t = default_tenant(b).await;
    let ctx = TenantContext {
        tenant_id: t,
        actor: UserId(0),
        role: Role::Super,
    };
    let name = uniq("verif_");
    let email = format!("{name}@Example.Test");
    let mk = |n: &str, e: Option<String>| NewUser {
        username: n.to_string(),
        email: e,
        password_hash: "h".into(),
        role: Role::Member,
    };
    let u = UserRepository::create(b, &ctx, mk(&name, Some(email.clone())))
        .await
        .unwrap();
    assert!(u.email_verified_at.is_none());

    // find_by_email: trimmed, case-insensitive, never matches usernames.
    let f = b
        .find_by_email(&format!("  {} ", email.to_uppercase()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.id, u.id);
    assert!(b.find_by_email(&name).await.unwrap().is_none());
    assert!(b.find_by_email("  ").await.unwrap().is_none());

    // set_email_verified keeps the first stamp.
    let t1 = Utc.with_ymd_and_hms(2030, 1, 1, 0, 0, 0).unwrap();
    let t2 = t1 + Duration::days(1);
    b.set_email_verified(u.id, t1).await.unwrap();
    b.set_email_verified(u.id, t2).await.unwrap();
    let g = UserRepository::get(b, &ctx, u.id).await.unwrap().unwrap();
    assert_eq!(g.email_verified_at, Some(t1));
    assert!(matches!(
        b.set_email_verified(UserId(i64::MAX), t1).await,
        Err(Error::NotFound)
    ));

    // Same address in another case keeps the stamp; a different one clears it.
    let patch = |e: Option<String>| UserPatch {
        username: None,
        email: Some(e),
        password_hash: None,
        role: None,
    };
    let g = UserRepository::update(b, &ctx, u.id, patch(Some(email.to_lowercase())))
        .await
        .unwrap();
    assert_eq!(g.email_verified_at, Some(t1));
    let g = UserRepository::update(
        b,
        &ctx,
        u.id,
        patch(Some(format!("new{name}@example.test"))),
    )
    .await
    .unwrap();
    assert!(g.email_verified_at.is_none());
    assert!(UserRepository::get(b, &ctx, u.id)
        .await
        .unwrap()
        .unwrap()
        .email_verified_at
        .is_none());

    // Tokens.
    let now = Utc::now();
    let new = |purpose, hash: &str, ttl: i64| NewAuthToken {
        user_id: u.id,
        purpose,
        token_hash: hash.to_string(),
        expires_at: now + Duration::seconds(ttl),
    };
    let h1 = uniq("h1_");
    let h2 = uniq("h2_");
    let h3 = uniq("h3_");
    b.issue_token(&new(TokenPurpose::ResetPassword, &h1, 3600))
        .await
        .unwrap();
    // Wrong purpose and unknown hash don't match.
    assert!(b
        .consume_token(TokenPurpose::VerifyEmail, &h1, now)
        .await
        .unwrap()
        .is_none());
    assert!(b
        .consume_token(TokenPurpose::ResetPassword, "nope", now)
        .await
        .unwrap()
        .is_none());
    // Reissuing supersedes the earlier link; other purposes are untouched.
    b.issue_token(&new(TokenPurpose::ResetPassword, &h2, 3600))
        .await
        .unwrap();
    b.issue_token(&new(TokenPurpose::VerifyEmail, &h3, 3600))
        .await
        .unwrap();
    assert!(b
        .consume_token(TokenPurpose::ResetPassword, &h1, now)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        b.consume_token(TokenPurpose::ResetPassword, &h2, now)
            .await
            .unwrap(),
        Some(u.id)
    );
    // Single use.
    assert!(b
        .consume_token(TokenPurpose::ResetPassword, &h2, now)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        b.consume_token(TokenPurpose::VerifyEmail, &h3, now)
            .await
            .unwrap(),
        Some(u.id)
    );
    // Expiry: consume refuses, purge removes.
    let h4 = uniq("h4_");
    b.issue_token(&new(TokenPurpose::ResetPassword, &h4, 60))
        .await
        .unwrap();
    let later = now + Duration::seconds(61);
    assert!(b
        .consume_token(TokenPurpose::ResetPassword, &h4, later)
        .await
        .unwrap()
        .is_none());
    assert!(b.purge_expired_tokens(later).await.unwrap() >= 1);
    assert!(b
        .consume_token(TokenPurpose::ResetPassword, &h4, now)
        .await
        .unwrap()
        .is_none());
    // Unknown user.
    let bad = NewAuthToken {
        user_id: UserId(i64::MAX),
        purpose: TokenPurpose::VerifyEmail,
        token_hash: uniq("h5_"),
        expires_at: now + Duration::seconds(60),
    };
    assert!(matches!(b.issue_token(&bad).await, Err(Error::NotFound)));
    // Deleting the user removes their tokens.
    let h6 = uniq("h6_");
    b.issue_token(&new(TokenPurpose::ResetPassword, &h6, 3600))
        .await
        .unwrap();
    UserRepository::delete(b, &ctx, u.id).await.unwrap();
    assert!(b
        .consume_token(TokenPurpose::ResetPassword, &h6, now)
        .await
        .unwrap()
        .is_none());
}

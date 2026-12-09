//! Unit-level tests of the pure `transform` (no database involved).

use chrono::{DateTime, TimeZone, Utc};
use qr_core::{ImageFormat, QrKind, QrState, Role, StaticContent};
use qr_db_sqlite::import::{ImportBatch, ImportQrcode, SourceTable};
use qr_import::report::{IssueKind, Severity};
use qr_import::source::{RawDynamic, RawStatic, RawUser, SourceData};
use qr_import::static_payload::Fidelity;
use qr_import::{transform, Report, TransformOptions};

const NOW: i64 = 1_800_000_000;

fn opts() -> TransformOptions {
    TransformOptions {
        now: Utc.timestamp_opt(NOW, 0).unwrap(),
        ..TransformOptions::default()
    }
}

fn user(id: i64, name: &str, ty: &str) -> RawUser {
    RawUser {
        id,
        username: name.into(),
        password: format!("$2y$10$hash{id}"),
        user_type: Some(ty.into()),
    }
}

fn dynamic(id: i64, ident: &str, link: &str) -> RawDynamic {
    RawDynamic {
        id,
        id_owner: None,
        filename: format!("code{id}"),
        identifier: ident.into(),
        link: link.into(),
        format: Some("png".into()),
        state: Some("enable".into()),
        scan: Some(0),
        created_at: Some("2024-01-15 12:00:00".into()),
        updated_at: Some("2024-01-15 12:00:00".into()),
        created_by: Some(1),
    }
}

fn stat(id: i64, ty: &str, content: &str) -> RawStatic {
    RawStatic {
        id,
        id_owner: None,
        filename: format!("s{id}"),
        kind: ty.into(),
        content: content.into(),
        format: Some("png".into()),
        created_at: Some("2024-01-15 12:00:00".into()),
        updated_at: Some("2024-01-15 12:00:00".into()),
        created_by: Some(1),
    }
}

fn base_users() -> Vec<RawUser> {
    vec![
        user(1, "root", "super"),
        user(2, "alice", "admin"),
        user(3, "bob", "user"),
    ]
}

fn run_with(
    users: Vec<RawUser>,
    dynamic: Vec<RawDynamic>,
    statics: Vec<RawStatic>,
    o: &TransformOptions,
) -> (ImportBatch, Report) {
    transform(
        &SourceData {
            users,
            dynamic,
            statics,
        },
        o,
    )
}

fn dyn_only(rows: Vec<RawDynamic>) -> (ImportBatch, Report) {
    run_with(base_users(), rows, vec![], &opts())
}

fn only_dynamic(b: &ImportBatch, src_id: i64) -> &ImportQrcode {
    b.qrcodes
        .iter()
        .find(|q| q.source_table == SourceTable::Dynamic && q.source_id == src_id)
        .unwrap_or_else(|| panic!("dynamic {src_id} not imported"))
}

fn dyn_of(q: &ImportQrcode) -> &qr_core::Dynamic {
    match &q.kind {
        QrKind::Dynamic(d) => d,
        _ => panic!("not dynamic"),
    }
}

fn kinds(r: &Report, sev: Severity) -> Vec<IssueKind> {
    r.issues
        .iter()
        .filter(|i| i.severity == sev)
        .map(|i| i.kind)
        .collect()
}

fn ids_of(r: &Report, k: IssueKind) -> Vec<i64> {
    r.issues
        .iter()
        .filter(|i| i.kind == k)
        .filter_map(|i| i.source_id)
        .collect()
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, s).unwrap()
}

// ------------------------------------------------------------ entities

#[test]
fn filename_and_link_are_entity_decoded_once() {
    let mut d = dynamic(1, "abc12", "https://x.test/?a=1&amp;b=2&amp;amp;c");
    d.filename =
        "Tom &amp; Jerry&#039;s &lt;b&gt; &quot;q&quot; &amp;lt; &amp;amp; caf\u{e9} \u{2603}"
            .into();
    let (b, r) = dyn_only(vec![d]);
    let q = only_dynamic(&b, 1);
    assert_eq!(
        q.label,
        "Tom & Jerry's <b> \"q\" &lt; &amp; caf\u{e9} \u{2603}"
    );
    assert_eq!(dyn_of(q).target.as_str(), "https://x.test/?a=1&b=2&amp;c");
    assert_eq!(r.dynamic.imported, 1);
}

#[test]
fn empty_label_is_generated() {
    let mut d = dynamic(5, "abc12", "https://x.test/");
    d.filename = "  ".into();
    let (b, r) = dyn_only(vec![d]);
    assert_eq!(only_dynamic(&b, 5).label, "Imported dynamic #5");
    assert_eq!(ids_of(&r, IssueKind::EmptyLabel), vec![5]);
}

// --------------------------------------------------------------- users

#[test]
fn roles_are_mapped_and_unknown_becomes_member_with_warning() {
    let users = vec![
        user(1, "s", "super"),
        user(2, "a", "admin"),
        user(3, "u", "user"),
        user(4, "x", "wizard"),
        RawUser {
            user_type: None,
            ..user(5, "n", "")
        },
    ];
    let (b, r) = run_with(users, vec![], vec![], &opts());
    let roles: Vec<_> = b.users.iter().map(|u| u.role).collect();
    assert_eq!(
        roles,
        vec![
            Role::Super,
            Role::Admin,
            Role::Member,
            Role::Member,
            Role::Member
        ]
    );
    assert_eq!(ids_of(&r, IssueKind::UnknownRole), vec![4, 5]);
    assert_eq!(r.users.imported, 5);
}

#[test]
fn password_hash_is_verbatim_and_created_at_is_import_time() {
    let (b, _) = run_with(base_users(), vec![], vec![], &opts());
    assert_eq!(b.users[0].password_hash, "$2y$10$hash1");
    assert_eq!(b.users[0].created_at.timestamp(), NOW);
}

#[test]
fn non_bcrypt_hash_is_warned() {
    let mut u = user(1, "root", "super");
    u.password = "plaintext".into();
    let (b, r) = run_with(vec![u], vec![], vec![], &opts());
    assert_eq!(b.users.len(), 1);
    assert_eq!(ids_of(&r, IssueKind::NoPasswordHash), vec![1]);
}

#[test]
fn email_shaped_username_becomes_email() {
    let users = vec![user(1, "root", "super"), user(7, "bob@example.com", "user")];
    let (b, r) = run_with(users, vec![], vec![], &opts());
    let u = &b.users[1];
    assert_eq!(u.username, "bob_example.com");
    assert_eq!(u.email.as_deref(), Some("bob@example.com"));
    assert_eq!(r.renamed_users.len(), 1);
    let ren = &r.renamed_users[0];
    assert_eq!(ren.source_id, 7);
    assert_eq!(ren.original, "bob@example.com");
    assert_eq!(ren.email.as_deref(), Some("bob@example.com"));
    assert!(ren.reason.contains("'@'"));
}

#[test]
fn non_email_at_username_is_only_sanitised() {
    let users = vec![
        user(1, "a@b", "super"),     // no dot in domain
        user(2, "@lead", "user"),    // empty local part
        user(3, "x@@y.com", "user"), // two @
        user(4, "has space@x.com", "user"),
    ];
    let (b, _) = run_with(users, vec![], vec![], &opts());
    let names: Vec<_> = b.users.iter().map(|u| u.username.as_str()).collect();
    assert_eq!(names, vec!["a_b", "_lead", "x__y.com", "has_space_x.com"]);
    assert!(b.users.iter().all(|u| u.email.is_none()));
}

#[test]
fn username_sanitising_rules() {
    let long = "x".repeat(100);
    let users = vec![
        user(1, "john doe", "super"),
        user(2, "  padded  ", "user"),
        user(3, "Jos\u{e9}", "user"),
        user(4, "a/b\\c", "user"),
        user(5, &long, "user"),
        user(6, "   ", "user"),
        user(7, "ok.name-1_x", "user"),
    ];
    let (b, r) = run_with(users, vec![], vec![], &opts());
    let n: Vec<_> = b.users.iter().map(|u| u.username.clone()).collect();
    assert_eq!(n[0], "john_doe");
    assert_eq!(n[1], "padded");
    assert_eq!(n[2], "Jos\u{e9}", "unicode letters are legal and kept");
    assert_eq!(n[3], "a_b_c");
    assert_eq!(n[4].chars().count(), 64);
    assert_eq!(n[5], "user");
    assert_eq!(n[6], "ok.name-1_x");
    // 5 renamed; the unicode name and the clean one are untouched.
    assert_eq!(r.renamed_users.len(), 5);
    assert!(!r
        .renamed_users
        .iter()
        .any(|x| x.source_id == 7 || x.source_id == 3));
}

#[test]
fn case_insensitive_username_collisions_are_deterministic() {
    // Input order is shuffled: the lowest source id always wins.
    let users = vec![
        user(9, "BOB", "user"),
        user(1, "root", "super"),
        user(4, "bob", "user"),
        user(6, "Bob", "user"),
        user(7, "bob_2", "user"),
    ];
    let (b, r) = run_with(users.clone(), vec![], vec![], &opts());
    let by: std::collections::HashMap<_, _> = b
        .users
        .iter()
        .map(|u| (u.source_id, u.username.clone()))
        .collect();
    assert_eq!(by[&4], "bob");
    assert_eq!(by[&6], "Bob_2");
    // "bob_2" (id 7) was free of its own accord? No: "Bob_2" took bob_2's lowercase.
    assert_eq!(by[&7], "bob_2_2");
    assert_eq!(by[&9], "BOB_3");
    let lcs: std::collections::HashSet<_> =
        b.users.iter().map(|u| u.username.to_lowercase()).collect();
    assert_eq!(lcs.len(), b.users.len());
    assert_eq!(r.renamed_users.len(), 3);
    assert!(r.renamed_users.iter().any(|x| x.reason.contains("user #4")));
    // Same result for any input order.
    let mut rev = users;
    rev.reverse();
    let (b2, _) = run_with(rev, vec![], vec![], &opts());
    assert_eq!(b.users, b2.users);
}

#[test]
fn colliding_usernames_that_are_emails() {
    let users = vec![
        user(1, "root", "super"),
        user(2, "Bob@Example.com", "user"),
        user(3, "bob@example.com", "user"),
        user(4, "bob_example.com", "user"),
    ];
    let (b, r) = run_with(users, vec![], vec![], &opts());
    let u2 = &b.users[1];
    let u3 = &b.users[2];
    let u4 = &b.users[3];
    assert_eq!(u2.username, "Bob_Example.com");
    assert_eq!(u2.email.as_deref(), Some("Bob@Example.com"));
    assert_eq!(u3.username, "bob_example.com_2");
    assert_eq!(u3.email, None, "second claimant loses the colliding email");
    assert_eq!(u4.username, "bob_example.com_3");
    assert_eq!(ids_of(&r, IssueKind::EmailDropped), vec![3]);
    // The uniqueness the backend enforces holds.
    let mut names = std::collections::HashSet::new();
    assert!(b
        .users
        .iter()
        .all(|u| names.insert(u.username.to_lowercase())));
}

#[test]
fn suffix_respects_the_64_char_limit() {
    let n = "a".repeat(64);
    let users = vec![user(1, &n, "super"), user(2, &n.to_uppercase(), "user")];
    let (b, _) = run_with(users, vec![], vec![], &opts());
    assert_eq!(b.users[1].username.chars().count(), 64);
    assert!(b.users[1].username.ends_with("_2"));
}

#[test]
fn no_super_user_is_flagged() {
    let (_, r) = run_with(vec![user(1, "a", "admin")], vec![], vec![], &opts());
    assert_eq!(r.issue_count(IssueKind::NoSuperUser), 1);
    let (_, r) = run_with(base_users(), vec![], vec![], &opts());
    assert_eq!(r.issue_count(IssueKind::NoSuperUser), 0);
}

// ------------------------------------------------------------- owners

#[test]
fn owner_mapping_and_orphans() {
    let mut a = dynamic(1, "aaaaa", "https://x.test/1");
    a.id_owner = Some(2);
    let mut b_ = dynamic(2, "bbbbb", "https://x.test/2");
    b_.id_owner = Some(99);
    let c = dynamic(3, "ccccc", "https://x.test/3");
    let mut d = dynamic(4, "ddddd", "https://x.test/4");
    d.id_owner = Some(0);
    let (b, r) = dyn_only(vec![a, b_, c, d]);
    assert_eq!(only_dynamic(&b, 1).owner_source_id, Some(2));
    assert_eq!(only_dynamic(&b, 2).owner_source_id, None);
    assert_eq!(only_dynamic(&b, 3).owner_source_id, None);
    assert_eq!(only_dynamic(&b, 4).owner_source_id, None);
    assert_eq!(
        ids_of(&r, IssueKind::OrphanOwner),
        vec![2, 4],
        "NULL is not an orphan"
    );
    assert_eq!(r.dynamic.imported, 4);
}

#[test]
fn created_by_fallbacks() {
    let mut a = dynamic(1, "aaaaa", "https://x.test/1");
    a.created_by = Some(3); // exists
    let mut b_ = dynamic(2, "bbbbb", "https://x.test/2");
    b_.created_by = Some(77); // gone
    let mut c = dynamic(3, "ccccc", "https://x.test/3");
    c.created_by = None;
    let (b, r) = dyn_only(vec![a, b_, c]);
    assert_eq!(only_dynamic(&b, 1).created_by_source_id, Some(3));
    assert_eq!(
        only_dynamic(&b, 2).created_by_source_id,
        Some(1),
        "first Super"
    );
    assert_eq!(only_dynamic(&b, 3).created_by_source_id, Some(1));
    assert_eq!(ids_of(&r, IssueKind::CreatedByFallback), vec![2, 3]);

    // No Super: lowest user id. Super that is not the lowest id: the Super.
    let users = vec![
        user(5, "m", "user"),
        user(8, "s", "super"),
        user(2, "a", "admin"),
    ];
    let mut x = dynamic(1, "aaaaa", "https://x.test/1");
    x.created_by = Some(404);
    let (b, _) = run_with(users, vec![x.clone()], vec![], &opts());
    assert_eq!(only_dynamic(&b, 1).created_by_source_id, Some(8));
    let users = vec![user(5, "m", "user"), user(2, "a", "admin")];
    let (b, _) = run_with(users, vec![x.clone()], vec![], &opts());
    assert_eq!(only_dynamic(&b, 1).created_by_source_id, Some(2));
    // No users at all.
    let (b, _) = run_with(vec![], vec![x], vec![], &opts());
    assert_eq!(only_dynamic(&b, 1).created_by_source_id, None);
}

// -------------------------------------------------------------- links

#[test]
fn bad_links_are_skipped_and_listed() {
    let bad = [
        "javascript:alert(1)",
        "/relative/path",
        "//evil.test/x",
        "ftp://files.test/f",
        "",
        "not a url",
        "http://",
        "data:text/html,hi",
        "mailto:a@b.test",
        "www.example.com",
    ];
    let mut rows: Vec<RawDynamic> = bad
        .iter()
        .enumerate()
        .map(|(i, l)| dynamic(i as i64 + 1, &format!("id{i:03}"), l))
        .collect();
    rows.push(dynamic(
        100,
        "good1",
        "HTTPS://Example.COM/Path?a=1&amp;b=2#frag",
    ));
    rows.push(dynamic(101, "good2", "  http://example.org/x  "));
    rows.push(dynamic(102, "good3", "javascript:alert(&#039;x&#039;)"));
    let (b, r) = dyn_only(rows);
    assert_eq!(r.dynamic.read, 13);
    assert_eq!(r.dynamic.imported, 2);
    assert_eq!(r.dynamic.skipped, 11);
    assert_eq!(
        ids_of(&r, IssueKind::InvalidLink),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 102]
    );
    assert_eq!(
        dyn_of(only_dynamic(&b, 100)).target.as_str(),
        "https://example.com/Path?a=1&b=2#frag"
    );
    assert_eq!(
        dyn_of(only_dynamic(&b, 101)).target.as_str(),
        "http://example.org/x"
    );
    assert!(r.skipped_issues().all(|i| i.severity == Severity::Skipped));
}

// ---------------------------------------------------- state / scan / fmt

#[test]
fn state_scan_and_format_mapping() {
    let mut rows = Vec::new();
    for (i, (state, scan, fmt)) in [
        (Some("enable"), Some(5), Some("png")),
        (Some("disable"), Some(0), Some("svg")),
        (Some("enabled"), Some(-3), Some("svgbw")),
        (None, None, Some("JPG")),
        (Some(""), Some(12), Some("gif")),
        (Some("enable"), Some(1), Some("eps")),
        (Some("enable"), Some(1), None),
        (Some("enable"), Some(1), Some("webp")),
        (Some(" enable "), Some(2), Some("PNG")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut d = dynamic(i as i64 + 1, &format!("k{i:04}"), "https://x.test/");
        d.state = state.map(str::to_owned);
        d.scan = scan;
        d.format = fmt.map(str::to_owned);
        rows.push(d);
    }
    let (b, r) = dyn_only(rows);
    let get = |i| only_dynamic(&b, i);
    assert_eq!(dyn_of(get(1)).state, QrState::Enabled);
    assert_eq!(dyn_of(get(1)).scan_count, 5);
    assert_eq!(dyn_of(get(2)).state, QrState::Disabled);
    assert_eq!(
        dyn_of(get(3)).state,
        QrState::Disabled,
        "unknown -> Disabled"
    );
    assert_eq!(dyn_of(get(3)).scan_count, 0, "negative -> 0");
    assert_eq!(dyn_of(get(4)).state, QrState::Disabled);
    assert_eq!(dyn_of(get(5)).scan_count, 12);
    assert_eq!(dyn_of(get(9)).state, QrState::Enabled);
    assert_eq!(ids_of(&r, IssueKind::UnknownState), vec![3, 4, 5]);
    assert_eq!(ids_of(&r, IssueKind::NegativeScanCount), vec![3]);

    let fm = |i| get(i).render.format;
    assert_eq!(fm(1), ImageFormat::Png);
    assert_eq!(fm(2), ImageFormat::Svg);
    assert_eq!(fm(3), ImageFormat::Svg);
    for i in [4, 5, 6, 7, 8] {
        assert_eq!(fm(i), ImageFormat::Png, "row {i}");
    }
    assert_eq!(fm(9), ImageFormat::Png);
    assert_eq!(
        ids_of(&r, IssueKind::UnsupportedFormat),
        vec![4, 5, 6, 7, 8]
    );
    assert_eq!(r.formats["png"], 2);
    assert_eq!(r.formats["jpg"], 1);
    assert_eq!(r.formats["(none)"], 1);
    // Defaults except the UI size.
    let o = get(1).render;
    assert_eq!(o.size_px, 300);
    assert_eq!(o.ecc, qr_core::Ecc::L);
    assert_eq!(o.foreground, qr_core::Rgb::BLACK);
    assert_eq!(o.background, qr_core::Rgb::WHITE);
}

// -------------------------------------------------------- identifiers

#[test]
fn identifiers_are_preserved_exactly_duplicates_skipped() {
    let rows = vec![
        dynamic(3, "Ab9xZ", "https://x.test/3"),
        dynamic(1, "Ab9xZ", "https://x.test/1"), // lower id wins
        dynamic(2, "ab9xz", "https://x.test/2"), // differs by case only
        dynamic(4, "has-dash", "https://x.test/4"),
        dynamic(5, "", "https://x.test/5"),
        dynamic(6, &"z".repeat(33), "https://x.test/6"),
        dynamic(7, "sp ace", "https://x.test/7"),
    ];
    let (b, r) = dyn_only(rows);
    assert_eq!(dyn_of(only_dynamic(&b, 1)).identifier.0, "Ab9xZ");
    assert_eq!(dyn_of(only_dynamic(&b, 2)).identifier.0, "ab9xz");
    assert!(b
        .qrcodes
        .iter()
        .all(|q| !(q.source_table == SourceTable::Dynamic && q.source_id == 3)));
    assert_eq!(ids_of(&r, IssueKind::DuplicateIdentifier), vec![3]);
    assert_eq!(ids_of(&r, IssueKind::InvalidIdentifier), vec![4, 5, 6, 7]);
    assert_eq!(ids_of(&r, IssueKind::CaseCollidingIdentifier), vec![2]);
    assert_eq!(r.dynamic.imported, 2);
    assert_eq!(r.dynamic.skipped, 5);
}

#[test]
fn a_skipped_row_does_not_claim_its_identifier() {
    let rows = vec![
        dynamic(1, "same1", "javascript:alert(1)"),
        dynamic(2, "same1", "https://x.test/ok"),
    ];
    let (b, r) = dyn_only(rows);
    assert_eq!(b.qrcodes.len(), 1);
    assert_eq!(only_dynamic(&b, 2).source_id, 2);
    assert_eq!(ids_of(&r, IssueKind::InvalidLink), vec![1]);
    assert_eq!(r.issue_count(IssueKind::DuplicateIdentifier), 0);
}

// ----------------------------------------------------------- timezones

fn ts_of(created: &str, tz: &str) -> (DateTime<Utc>, Report) {
    let mut d = dynamic(1, "abcde", "https://x.test/");
    d.created_at = Some(created.into());
    d.updated_at = Some(created.into());
    let o = TransformOptions {
        source_tz: tz.parse().unwrap(),
        ..opts()
    };
    let (b, r) = run_with(base_users(), vec![d], vec![], &o);
    (only_dynamic(&b, 1).created_at, r)
}

#[test]
fn utc_is_the_default() {
    let (t, r) = ts_of("2024-01-15 12:00:00", "UTC");
    assert_eq!(t, utc(2024, 1, 15, 12, 0, 0));
    assert!(r.issues.is_empty());
    assert_eq!(TransformOptions::default().source_tz, chrono_tz::UTC);
}

#[test]
fn berlin_winter_and_summer() {
    assert_eq!(
        ts_of("2024-01-15 12:00:00", "Europe/Berlin").0,
        utc(2024, 1, 15, 11, 0, 0)
    );
    assert_eq!(
        ts_of("2024-07-01 12:00:00", "Europe/Berlin").0,
        utc(2024, 7, 1, 10, 0, 0)
    );
}

#[test]
fn berlin_dst_edges() {
    // Spring forward 2024-03-31 02:00 -> 03:00: 02:30 does not exist.
    let (t, r) = ts_of("2024-03-31 02:30:00", "Europe/Berlin");
    assert_eq!(
        t,
        utc(2024, 3, 31, 1, 30, 0),
        "interpreted with the pre-gap offset"
    );
    assert_eq!(r.issue_count(IssueKind::NonexistentLocalTime), 2); // created + updated
                                                                   // Just before / after the gap are plain.
    assert_eq!(
        ts_of("2024-03-31 01:59:59", "Europe/Berlin").0,
        utc(2024, 3, 31, 0, 59, 59)
    );
    assert_eq!(
        ts_of("2024-03-31 03:00:00", "Europe/Berlin").0,
        utc(2024, 3, 31, 1, 0, 0)
    );
    // Fall back 2024-10-27 03:00 -> 02:00: 02:30 happens twice; first (CEST).
    let (t, r) = ts_of("2024-10-27 02:30:00", "Europe/Berlin");
    assert_eq!(t, utc(2024, 10, 27, 0, 30, 0), "first occurrence = +02:00");
    assert_eq!(r.issue_count(IssueKind::AmbiguousLocalTime), 2);
    assert_eq!(
        ts_of("2024-10-27 03:00:00", "Europe/Berlin").0,
        utc(2024, 10, 27, 2, 0, 0)
    );
}

#[test]
fn other_zones_and_fractions() {
    assert_eq!(
        ts_of("2024-06-01 00:00:00", "America/New_York").0,
        utc(2024, 6, 1, 4, 0, 0)
    );
    assert_eq!(
        ts_of("2024-06-01 09:00:00", "Asia/Kolkata").0,
        utc(2024, 6, 1, 3, 30, 0)
    );
    let (t, _) = ts_of("2024-06-01 09:00:00.250", "UTC");
    assert_eq!(t.timestamp_subsec_millis(), 250);
}

#[test]
fn bad_timestamps_fall_back_with_warnings() {
    let mut d = dynamic(1, "abcde", "https://x.test/");
    d.created_at = Some("0000-00-00 00:00:00".into());
    d.updated_at = Some("2024-02-02 10:00:00".into());
    let mut e = dynamic(2, "abcdf", "https://x.test/");
    e.created_at = Some("2024-02-02 10:00:00".into());
    e.updated_at = None;
    let mut f = dynamic(3, "abcdg", "https://x.test/");
    f.created_at = None;
    f.updated_at = Some("garbage".into());
    let (b, r) = dyn_only(vec![d, e, f]);
    let q1 = only_dynamic(&b, 1);
    assert_eq!(q1.created_at, utc(2024, 2, 2, 10, 0, 0));
    assert_eq!(q1.updated_at, utc(2024, 2, 2, 10, 0, 0));
    let q2 = only_dynamic(&b, 2);
    assert_eq!(q2.updated_at, q2.created_at);
    let q3 = only_dynamic(&b, 3);
    assert_eq!(q3.created_at.timestamp(), NOW, "last resort: import time");
    assert!(r.issue_count(IssueKind::BadTimestamp) >= 4);
}

// ------------------------------------------------------------- strict

#[test]
fn strict_fails_only_on_skipped_rows() {
    let strict = TransformOptions {
        strict: true,
        ..opts()
    };
    // Warnings only (orphan owner, unknown state) -> fine.
    let mut a = dynamic(1, "aaaaa", "https://x.test/");
    a.id_owner = Some(99);
    a.state = Some("weird".into());
    let (_, r) = run_with(base_users(), vec![a.clone()], vec![], &strict);
    assert!(r.warning_count() >= 2);
    assert_eq!(r.total_skipped(), 0);
    assert!(!r.strict_violation());

    // One skipped row -> violation, but only when strict.
    let bad = dynamic(2, "bbbbb", "javascript:x");
    let (_, r) = run_with(base_users(), vec![a.clone(), bad.clone()], vec![], &strict);
    assert!(r.strict_violation());
    assert_eq!(r.total_skipped(), 1);
    let (_, r) = run_with(base_users(), vec![a, bad], vec![], &opts());
    assert!(!r.strict_violation(), "not strict -> skipping is fine");

    // A skipped static counts too.
    let empty = stat(1, "text", "<strong>Text:</strong> ");
    let (_, r) = run_with(base_users(), vec![], vec![empty], &strict);
    assert!(r.strict_violation());
}

// -------------------------------------------------------------- statics

fn text_static(id: i64, payload: &str) -> RawStatic {
    stat(id, "text", &format!("<strong>Text:</strong> {payload}"))
}

fn static_text(b: &ImportBatch, id: i64) -> String {
    let q = b
        .qrcodes
        .iter()
        .find(|q| q.source_table == SourceTable::Static && q.source_id == id)
        .unwrap_or_else(|| panic!("static {id} not imported"));
    match &q.kind {
        QrKind::Static(StaticContent::Text { text }) => text.clone(),
        o => panic!("unexpected {o:?}"),
    }
}

#[test]
fn static_text_payload_is_byte_exact_after_entity_decoding() {
    // PHP stored htmlspecialchars("<strong>Text:</strong> " . $text).
    let original = "Tom & Jerry <b>\"hi\"</b> it's &amp; &lt; caf\u{e9} \u{2603}\nline2";
    let stored = "&lt;strong&gt;Text:&lt;/strong&gt; Tom &amp; Jerry &lt;b&gt;&quot;hi&quot;&lt;/b&gt; it&#039;s &amp;amp; &amp;lt; caf\u{e9} \u{2603}\nline2";
    let row = stat(1, "text", stored);
    let (b, r) = run_with(base_users(), vec![], vec![row], &opts());
    assert_eq!(static_text(&b, 1), original);
    assert_eq!(r.static_codes[0].fidelity, Fidelity::Exact);
    assert_eq!(r.static_codes[0].original_type, "text");
}

#[test]
fn static_types_are_rebuilt_into_the_php_payload() {
    let cases = [
        (
            "email",
            "&lt;strong&gt;Email:&lt;/strong&gt; a@b.test&lt;br&gt;&lt;strong&gt;Subject:&lt;/strong&gt; Hi&lt;br&gt;&lt;strong&gt;Message:&lt;/strong&gt; A &amp;amp; B",
            "MATMSG:TO:a@b.test;SUB:Hi;BODY:A &amp; B;",
        ),
        (
            "phone",
            "&lt;strong&gt;Phone number:&lt;/strong&gt; 447700900123",
            "TEL:447700900123",
        ),
        (
            "wifi",
            "&lt;strong&gt;Encryption:&lt;/strong&gt; WPA&lt;br&gt;&lt;strong&gt;SSID:&lt;/strong&gt; Caf&amp;eacute;&lt;br&gt;&lt;strong&gt;Password:&lt;/strong&gt; p&amp;#039;w",
            "WIFI:T:WPA;S:Caf&eacute;;P:p&#039;w;",
        ),
        (
            "2fa",
            "&lt;strong&gt;Type:&lt;/strong&gt; totp&lt;br&gt;&lt;strong&gt;Secret:&lt;/strong&gt; JBSWY3DP&lt;br&gt;&lt;strong&gt;Label:&lt;/strong&gt; Ex:a@x.test",
            "otpauth://totp/Ex%3Aa%40x.test?secret=JBSWY3DP",
        ),
    ];
    let rows: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(i, (ty, stored, _))| stat(i as i64 + 1, ty, stored))
        .collect();
    let (b, r) = run_with(base_users(), vec![], rows, &opts());
    for (i, (_, _, want)) in cases.iter().enumerate() {
        assert_eq!(&static_text(&b, i as i64 + 1), want);
    }
    assert!(r
        .static_codes
        .iter()
        .all(|s| s.fidelity == Fidelity::Reconstructed));
    assert_eq!(r.statics.imported, 4);
}

#[test]
fn degraded_statics_import_as_text_or_are_skipped() {
    let v = stat(
        1,
        "vcard",
        "&lt;div class=&quot;row&quot;&gt;&lt;strong&gt;Full name:&lt;/strong&gt; Jo&lt;br&gt;&lt;strong&gt;Email:&lt;/strong&gt; j@x.test&lt;/div&gt;",
    );
    let g = stat(2, "phone", "garbage");
    let (b, r) = run_with(base_users(), vec![], vec![v.clone(), g.clone()], &opts());
    assert_eq!(static_text(&b, 1), "Full name: Jo\nEmail: j@x.test");
    assert_eq!(ids_of(&r, IssueKind::StaticDegraded), vec![1, 2]);
    assert_eq!(r.statics.imported, 2);

    let o = TransformOptions {
        skip_degraded: true,
        ..opts()
    };
    let (b, r) = run_with(base_users(), vec![], vec![v, g], &o);
    assert!(b.qrcodes.is_empty());
    assert_eq!(
        ids_of(&r, IssueKind::StaticSkippedUnrecoverable),
        vec![1, 2]
    );
    assert_eq!(r.statics.skipped, 2);
}

#[test]
fn oversized_and_empty_statics_are_skipped() {
    let big = "x".repeat(4000);
    let (b, r) = run_with(
        base_users(),
        vec![],
        vec![
            text_static(1, &big),
            text_static(2, ""),
            text_static(3, "ok"),
        ],
        &opts(),
    );
    assert_eq!(ids_of(&r, IssueKind::StaticTooLarge), vec![1]);
    assert_eq!(ids_of(&r, IssueKind::StaticEmpty), vec![2]);
    assert_eq!(b.qrcodes.len(), 1);
    assert_eq!(static_text(&b, 3), "ok");
    // Skipped codes do not pollute the format tally.
    assert_eq!(r.formats["png"], 1);
}

#[test]
fn static_original_types_are_recorded() {
    let rows = vec![
        text_static(1, "a"),
        stat(2, "vcard", "&lt;strong&gt;Full name:&lt;/strong&gt; X"),
        stat(3, "UNKNOWN", "x"),
    ];
    let (_, r) = run_with(base_users(), vec![], rows, &opts());
    let types: Vec<_> = r
        .static_codes
        .iter()
        .map(|s| s.original_type.as_str())
        .collect();
    assert_eq!(types, vec!["text", "vcard", "unknown"]);
}

// ----------------------------------------------------- unified ordering

#[test]
fn dynamic_and_static_share_one_chronological_id_space() {
    let mut d1 = dynamic(1, "aaaaa", "https://x.test/");
    d1.created_at = Some("2024-03-01 10:00:00".into());
    let mut d2 = dynamic(2, "bbbbb", "https://x.test/");
    d2.created_at = Some("2024-01-01 10:00:00".into());
    let mut s1 = text_static(1, "x");
    s1.created_at = Some("2024-02-01 10:00:00".into());
    let mut s2 = text_static(2, "y");
    s2.created_at = Some("2024-01-01 10:00:00".into()); // ties with d2: dynamic first
    let (b, _) = run_with(base_users(), vec![d1, d2], vec![s1, s2], &opts());
    let order: Vec<_> = b
        .qrcodes
        .iter()
        .map(|q| (q.source_table, q.source_id))
        .collect();
    assert_eq!(
        order,
        vec![
            (SourceTable::Dynamic, 2),
            (SourceTable::Static, 2),
            (SourceTable::Static, 1),
            (SourceTable::Dynamic, 1),
        ]
    );
}

#[test]
fn transform_is_deterministic_and_input_order_independent() {
    let rows = vec![
        dynamic(2, "bbbbb", "https://x.test/2"),
        dynamic(1, "aaaaa", "https://x.test/1"),
        dynamic(3, "aaaaa", "https://x.test/3"),
    ];
    let (b1, r1) = dyn_only(rows.clone());
    let mut rev = rows;
    rev.reverse();
    let (b2, r2) = dyn_only(rev);
    assert_eq!(b1, b2);
    assert_eq!(r1.issues, r2.issues);
    assert_eq!(
        kinds(&r1, Severity::Skipped),
        vec![IssueKind::DuplicateIdentifier]
    );
}

#[test]
fn report_text_mentions_skips_and_dry_run() {
    let rows = vec![
        dynamic(1, "aaaaa", "javascript:x"),
        dynamic(2, "bbbbb", "https://x.test/"),
    ];
    let (_, mut r) = dyn_only(rows);
    r.dry_run = true;
    let t = r.to_text();
    assert!(t.contains("DRY RUN"));
    assert!(t.contains("SKIPPED"));
    assert!(t.contains("invalid_link") && t.contains("#1"));
    let json = serde_json::to_string(&r).unwrap();
    assert!(json.contains("\"invalid_link\""));
}

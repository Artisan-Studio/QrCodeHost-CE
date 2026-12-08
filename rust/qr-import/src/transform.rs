//! The pure heart of the importer: raw PHP rows in, a ready-to-write
//! [`ImportBatch`] and a [`Report`] out. No I/O, no clock (the caller passes
//! `now`), fully deterministic.

use crate::html::decode_html_entities;
use crate::report::{Counts, Entity, IssueKind, Report, Severity, StaticInfo, UserRename};
use crate::source::{RawDynamic, RawStatic, RawUser, SourceData};
use crate::static_payload::{recover_payload, Fidelity};
use chrono::{DateTime, Duration, LocalResult, NaiveDateTime, Offset, TimeZone, Utc};
use chrono_tz::Tz;
use qr_core::{
    Dynamic, Identifier, ImageFormat, QrKind, QrRenderer, QrState, RenderOptions, Role,
    StaticContent,
};
use qr_db_sqlite::import::{ImportBatch, ImportQrcode, ImportUser, SourceTable};
use qr_render::QrCodeRenderer;
use std::collections::{HashMap, HashSet};
use url::Url;

pub const MAX_USERNAME: usize = 64;
pub const MAX_EMAIL: usize = 254;

#[derive(Debug, Clone)]
pub struct TransformOptions {
    /// Zone the naive MySQL DATETIMEs were written in (PHP `date()` uses the
    /// PHP server's zone).
    pub source_tz: Tz,
    /// Any skipped row fails the whole run (checked by the runner through
    /// [`Report::strict_violation`]).
    pub strict: bool,
    /// Import time: used as `created_at` of users (the PHP `users` table has
    /// no creation date) and as the last-resort timestamp of a code.
    pub now: DateTime<Utc>,
    /// Pixel size given to every imported code (PHP did not store it).
    pub size_px: u16,
    /// Skip static codes whose payload cannot be recovered
    /// ([`Fidelity::Degraded`]) instead of importing them as plain text.
    pub skip_degraded: bool,
}

impl Default for TransformOptions {
    fn default() -> Self {
        TransformOptions {
            source_tz: chrono_tz::UTC,
            strict: false,
            now: Utc::now(),
            size_px: 300,
            skip_degraded: false,
        }
    }
}

/// Everything decided, nothing written.
pub fn transform(src: &SourceData, opts: &TransformOptions) -> (ImportBatch, Report) {
    let mut report = Report {
        source_tz: opts.source_tz.name().to_owned(),
        strict: opts.strict,
        ..Report::default()
    };
    let mut batch = ImportBatch::default();

    let users = transform_users(&src.users, opts, &mut report);
    let known: HashSet<i64> = users.iter().map(|u| u.source_id).collect();
    let super_fallback = users
        .iter()
        .filter(|u| u.role == Role::Super)
        .map(|u| u.source_id)
        .min()
        .or_else(|| users.iter().map(|u| u.source_id).min());
    if !users.iter().any(|u| u.role == Role::Super) {
        report.push(
            Entity::User,
            IssueKind::NoSuperUser,
            Severity::Warning,
            None,
            "no Super user was imported; set ADMIN_USERNAME / ADMIN_PASSWORD when starting qr-ce to create one (it is only created while the instance has no Super user)",
        );
    }
    batch.users = users;

    let ctx = Ctx {
        opts,
        known: &known,
        super_fallback,
        renderer: QrCodeRenderer::new(),
    };
    let mut codes = transform_dynamic(&src.dynamic, &ctx, &mut report);
    codes.extend(transform_static(&src.statics, &ctx, &mut report));
    // Chronological, so the new (unified) ids follow creation order.
    codes.sort_by_key(|c| (c.created_at, c.source_table, c.source_id));
    batch.qrcodes = codes;
    (batch, report)
}

struct Ctx<'a> {
    opts: &'a TransformOptions,
    known: &'a HashSet<i64>,
    super_fallback: Option<i64>,
    renderer: QrCodeRenderer,
}

// ---------------------------------------------------------------- users

/// Same shape rule as the users module's email field.
pub fn is_plausible_email(e: &str) -> bool {
    if e.is_empty() || e.len() > MAX_EMAIL || e.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let Some((local, domain)) = e.split_once('@') else {
        return false;
    };
    !(local.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains(".."))
}

/// Letters/digits (any script, as the users module allows) and `. _ -` are
/// kept; everything else becomes `_`. Capped at 64 chars; never empty.
pub fn sanitize_username(s: &str) -> String {
    let cleaned: String = s
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_USERNAME)
        .collect();
    if cleaned.is_empty() {
        "user".to_owned()
    } else {
        cleaned
    }
}

fn transform_users(
    raw: &[RawUser],
    opts: &TransformOptions,
    report: &mut Report,
) -> Vec<ImportUser> {
    let mut rows: Vec<&RawUser> = raw.iter().collect();
    rows.sort_by_key(|u| u.id);
    report.users = Counts {
        read: rows.len(),
        ..Counts::default()
    };

    let mut taken_names: HashMap<String, i64> = HashMap::new();
    let mut taken_emails: HashMap<String, i64> = HashMap::new();
    let mut out = Vec::with_capacity(rows.len());

    for u in rows {
        let role = match u
            .user_type
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
        {
            Some(t) if Role::from_legacy(&t).is_some() => Role::from_legacy(&t).unwrap(),
            other => {
                report.push(
                    Entity::User,
                    IssueKind::UnknownRole,
                    Severity::Warning,
                    Some(u.id),
                    format!("unknown type {:?}; imported as a regular member", other),
                );
                Role::Member
            }
        };
        if !u.password.starts_with("$2") {
            report.push(
                Entity::User,
                IssueKind::NoPasswordHash,
                Severity::Warning,
                Some(u.id),
                "password is not a bcrypt hash; this user cannot log in until an admin sets a new password",
            );
        }

        let original = u.username.as_str();
        let trimmed = original.trim();
        let mut reasons: Vec<String> = Vec::new();
        let email_candidate = if trimmed.contains('@') && is_plausible_email(trimmed) {
            Some(trimmed.to_owned())
        } else {
            None
        };
        let base = sanitize_username(trimmed);
        if trimmed.is_empty() {
            reasons.push("empty username".into());
        } else {
            if trimmed != original {
                reasons.push("surrounding whitespace removed".into());
            }
            if base != trimmed {
                if trimmed.contains('@') {
                    reasons.push("'@' is not allowed in usernames".into());
                }
                if trimmed
                    .chars()
                    .any(|c| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '@')))
                {
                    reasons
                        .push("characters other than letters, digits . _ - replaced by '_'".into());
                }
                if trimmed.chars().count() > MAX_USERNAME {
                    reasons.push(format!("truncated to {MAX_USERNAME} characters"));
                }
            }
        }

        // Case-insensitive uniqueness, first (lowest id) wins.
        let mut username = base.clone();
        let mut n = 2usize;
        while let Some(owner) = taken_names.get(&username.to_lowercase()) {
            if n == 2 {
                reasons.push(format!(
                    "collides case-insensitively with user #{owner}; numeric suffix added"
                ));
            }
            let suffix = format!("_{n}");
            let keep = MAX_USERNAME.saturating_sub(suffix.chars().count());
            username = format!("{}{}", base.chars().take(keep).collect::<String>(), suffix);
            n += 1;
        }
        taken_names.insert(username.to_lowercase(), u.id);

        let mut email = None;
        if let Some(e) = email_candidate {
            match taken_emails.get(&e.to_lowercase()) {
                Some(owner) => report.push(
                    Entity::User,
                    IssueKind::EmailDropped,
                    Severity::Warning,
                    Some(u.id),
                    format!(
                        "email {e:?} is already used by user #{owner} (case-insensitive); not set on this user"
                    ),
                ),
                None => {
                    taken_emails.insert(e.to_lowercase(), u.id);
                    email = Some(e);
                }
            }
        }

        if username != original {
            let reason = if reasons.is_empty() {
                "normalised".to_owned()
            } else {
                reasons.join("; ")
            };
            report.push(
                Entity::User,
                IssueKind::UsernameRenamed,
                Severity::Warning,
                Some(u.id),
                format!("{original:?} -> {username:?}: {reason}"),
            );
            report.renamed_users.push(UserRename {
                source_id: u.id,
                original: original.to_owned(),
                username: username.clone(),
                email: email.clone(),
                reason,
            });
        }

        out.push(ImportUser {
            source_id: u.id,
            username,
            email,
            password_hash: u.password.clone(),
            role,
            created_at: opts.now,
        });
    }
    report.users.imported = out.len();
    out
}

// ----------------------------------------------------------- shared bits

fn parse_naive(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f"))
        .ok()
}

/// Naive local time in `tz` -> UTC. Ambiguous (clocks went back): the first
/// occurrence. Nonexistent (clocks jumped forward): interpreted with the
/// offset in force before the jump, so it lands just after the gap.
pub fn local_to_utc(naive: NaiveDateTime, tz: Tz) -> (DateTime<Utc>, Option<IssueKind>) {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => (t.with_timezone(&Utc), None),
        LocalResult::Ambiguous(first, _) => (
            first.with_timezone(&Utc),
            Some(IssueKind::AmbiguousLocalTime),
        ),
        LocalResult::None => {
            let before = tz
                .offset_from_utc_datetime(&(naive - Duration::days(1)))
                .fix()
                .local_minus_utc();
            (
                DateTime::<Utc>::from_naive_utc_and_offset(
                    naive - Duration::seconds(before as i64),
                    Utc,
                ),
                Some(IssueKind::NonexistentLocalTime),
            )
        }
    }
}

struct Stamps {
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn stamps(
    raw_created: &Option<String>,
    raw_updated: &Option<String>,
    entity: Entity,
    id: i64,
    ctx: &Ctx,
    report: &mut Report,
) -> Stamps {
    let mut conv = |field: &str, raw: &Option<String>| -> Option<DateTime<Utc>> {
        match raw.as_deref().map(str::trim) {
            None | Some("") => {
                report.push(
                    entity,
                    IssueKind::BadTimestamp,
                    Severity::Warning,
                    Some(id),
                    format!("{field} is empty"),
                );
                None
            }
            Some(s) => match parse_naive(s) {
                None => {
                    report.push(
                        entity,
                        IssueKind::BadTimestamp,
                        Severity::Warning,
                        Some(id),
                        format!("{field} {s:?} is not a valid datetime"),
                    );
                    None
                }
                Some(n) => {
                    let (t, issue) = local_to_utc(n, ctx.opts.source_tz);
                    if let Some(kind) = issue {
                        let what = if kind == IssueKind::AmbiguousLocalTime {
                            "is ambiguous in the source time zone (clocks went back); the first occurrence was used"
                        } else {
                            "does not exist in the source time zone (clocks jumped forward); shifted past the gap"
                        };
                        report.push(
                            entity,
                            kind,
                            Severity::Warning,
                            Some(id),
                            format!("{field} {s} {what}"),
                        );
                    }
                    Some(t)
                }
            },
        }
    };
    let c = conv("created_at", raw_created);
    let u = conv("updated_at", raw_updated);
    let created_at = c.or(u).unwrap_or(ctx.opts.now);
    let updated_at = u.unwrap_or(created_at);
    Stamps {
        created_at,
        updated_at,
    }
}

fn map_owner(
    owner: Option<i64>,
    entity: Entity,
    id: i64,
    ctx: &Ctx,
    report: &mut Report,
) -> Option<i64> {
    let o = owner?;
    if ctx.known.contains(&o) {
        Some(o)
    } else {
        report.push(
            entity,
            IssueKind::OrphanOwner,
            Severity::Warning,
            Some(id),
            format!("owner user #{o} does not exist; the code is now shared (no owner)"),
        );
        None
    }
}

fn map_created_by(
    by: Option<i64>,
    entity: Entity,
    id: i64,
    ctx: &Ctx,
    report: &mut Report,
) -> Option<i64> {
    match by {
        Some(b) if ctx.known.contains(&b) => Some(b),
        other => {
            report.push(
                entity,
                IssueKind::CreatedByFallback,
                Severity::Warning,
                Some(id),
                format!(
                    "creator {} does not exist; recorded as {}",
                    other.map_or("NULL".to_owned(), |b| format!("#{b}")),
                    ctx.super_fallback
                        .map_or("nobody".to_owned(), |s| format!("user #{s}"))
                ),
            );
            ctx.super_fallback
        }
    }
}

fn render_options(
    format: &Option<String>,
    entity: Entity,
    id: i64,
    ctx: &Ctx,
    report: &mut Report,
) -> RenderOptions {
    let key = format
        .as_deref()
        .map(|f| f.trim().to_ascii_lowercase())
        .unwrap_or_default();
    *report
        .formats
        .entry(if key.is_empty() {
            "(none)".into()
        } else {
            key.clone()
        })
        .or_insert(0) += 1;
    let fmt = match key.as_str() {
        "png" => ImageFormat::Png,
        "svg" | "svgbw" => ImageFormat::Svg,
        other => {
            report.push(
                entity,
                IssueKind::UnsupportedFormat,
                Severity::Warning,
                Some(id),
                format!(
                    "image format {:?} is not supported; the code renders as PNG",
                    other
                ),
            );
            ImageFormat::Png
        }
    };
    RenderOptions {
        size_px: ctx.opts.size_px,
        format: fmt,
        ..RenderOptions::default()
    }
}

fn label(filename: &str, kind: &str, id: i64, entity: Entity, report: &mut Report) -> String {
    let l = decode_html_entities(filename);
    if l.trim().is_empty() {
        report.push(
            entity,
            IssueKind::EmptyLabel,
            Severity::Warning,
            Some(id),
            "empty filename; label generated",
        );
        format!("Imported {kind} #{id}")
    } else {
        l
    }
}

fn short(s: &str) -> String {
    let t: String = s.chars().take(80).collect();
    if s.chars().count() > 80 {
        format!("{t}...")
    } else {
        t
    }
}

// --------------------------------------------------------------- dynamic

/// Accepts only absolute http(s) URLs with a host.
pub fn parse_http_url(s: &str) -> Option<Url> {
    let u = Url::parse(s.trim()).ok()?;
    (matches!(u.scheme(), "http" | "https") && u.host_str().is_some()).then_some(u)
}

fn transform_dynamic(raw: &[RawDynamic], ctx: &Ctx, report: &mut Report) -> Vec<ImportQrcode> {
    let mut rows: Vec<&RawDynamic> = raw.iter().collect();
    rows.sort_by_key(|r| r.id);
    report.dynamic.read = rows.len();
    let mut seen: HashMap<String, i64> = HashMap::new();
    let mut seen_lc: HashMap<String, (i64, String)> = HashMap::new();
    let mut out = Vec::new();

    for r in rows {
        let skip = |report: &mut Report, kind: IssueKind, msg: String| {
            report.dynamic.skipped += 1;
            report.push(Entity::Dynamic, kind, Severity::Skipped, Some(r.id), msg);
        };
        let Some(identifier) = Identifier::parse(&r.identifier) else {
            skip(
                report,
                IssueKind::InvalidIdentifier,
                format!(
                    "identifier {:?} is not 1-32 letters/digits, the new resolver would never serve it",
                    short(&r.identifier)
                ),
            );
            continue;
        };
        let link = decode_html_entities(&r.link);
        let Some(target) = parse_http_url(&link) else {
            skip(
                report,
                IssueKind::InvalidLink,
                format!("link {:?} is not an absolute http(s) URL", short(&link)),
            );
            continue;
        };
        if let Some(first) = seen.get(&identifier.0) {
            skip(
                report,
                IssueKind::DuplicateIdentifier,
                format!(
                    "identifier {:?} is already used by dynamic #{first}; the first one was kept",
                    identifier.0
                ),
            );
            continue;
        }
        if let Some((first, other)) = seen_lc.get(&identifier.0.to_lowercase()) {
            report.push(
                Entity::Dynamic,
                IssueKind::CaseCollidingIdentifier,
                Severity::Warning,
                Some(r.id),
                format!(
                    "identifier {:?} differs only in case from {other:?} of dynamic #{first}; the old MySQL lookup was case-insensitive, the new one is exact",
                    identifier.0
                ),
            );
        }
        seen.insert(identifier.0.clone(), r.id);
        seen_lc
            .entry(identifier.0.to_lowercase())
            .or_insert((r.id, identifier.0.clone()));

        let state = match r.state.as_deref().map(str::trim) {
            Some("enable") => QrState::Enabled,
            Some("disable") => QrState::Disabled,
            other => {
                report.push(
                    Entity::Dynamic,
                    IssueKind::UnknownState,
                    Severity::Warning,
                    Some(r.id),
                    format!("unknown state {other:?}; imported as disabled"),
                );
                QrState::Disabled
            }
        };
        let scan = match r.scan {
            Some(n) if n >= 0 => n as u64,
            Some(n) => {
                report.push(
                    Entity::Dynamic,
                    IssueKind::NegativeScanCount,
                    Severity::Warning,
                    Some(r.id),
                    format!("scan count {n} is negative; imported as 0"),
                );
                0
            }
            None => 0,
        };
        let render = render_options(&r.format, Entity::Dynamic, r.id, ctx, report);
        let st = stamps(
            &r.created_at,
            &r.updated_at,
            Entity::Dynamic,
            r.id,
            ctx,
            report,
        );
        let owner = map_owner(r.id_owner, Entity::Dynamic, r.id, ctx, report);
        let created_by = map_created_by(r.created_by, Entity::Dynamic, r.id, ctx, report);
        let label = label(&r.filename, "dynamic", r.id, Entity::Dynamic, report);

        report.dynamic.imported += 1;
        out.push(ImportQrcode {
            source_table: SourceTable::Dynamic,
            source_id: r.id,
            owner_source_id: owner,
            created_by_source_id: created_by,
            label,
            render,
            kind: QrKind::Dynamic(Dynamic {
                identifier,
                domain_id: None,
                target,
                state,
                scan_count: scan,
            }),
            created_at: st.created_at,
            updated_at: st.updated_at,
        });
    }
    out
}

// ---------------------------------------------------------------- static

fn transform_static(raw: &[RawStatic], ctx: &Ctx, report: &mut Report) -> Vec<ImportQrcode> {
    let mut rows: Vec<&RawStatic> = raw.iter().collect();
    rows.sort_by_key(|r| r.id);
    report.statics.read = rows.len();
    let mut out = Vec::new();

    for r in rows {
        let skip = |report: &mut Report, kind: IssueKind, msg: String| {
            report.statics.skipped += 1;
            report.push(Entity::Static, kind, Severity::Skipped, Some(r.id), msg);
        };
        let kind = r.kind.trim().to_ascii_lowercase();
        let content = decode_html_entities(&r.content);
        let rec = recover_payload(&kind, &content);
        if rec.fidelity == Fidelity::Degraded && ctx.opts.skip_degraded {
            skip(
                report,
                IssueKind::StaticSkippedUnrecoverable,
                format!(
                    "type {kind:?}: {}",
                    rec.note.as_deref().unwrap_or("payload cannot be recovered")
                ),
            );
            continue;
        }
        if rec.payload.trim().is_empty() {
            skip(
                report,
                IssueKind::StaticEmpty,
                format!("type {kind:?}: recovered payload is empty"),
            );
            continue;
        }
        // Does the payload fit a QR code at all? (The format does not matter.)
        let probe = RenderOptions {
            size_px: ctx.opts.size_px,
            ..RenderOptions::default()
        };
        if let Err(e) = ctx.renderer.render(&rec.payload, &probe) {
            skip(
                report,
                IssueKind::StaticTooLarge,
                format!(
                    "type {kind:?}: payload of {} bytes does not fit a QR code ({e})",
                    rec.payload.len()
                ),
            );
            continue;
        }
        let render = render_options(&r.format, Entity::Static, r.id, ctx, report);
        if rec.fidelity == Fidelity::Degraded {
            report.push(
                Entity::Static,
                IssueKind::StaticDegraded,
                Severity::Warning,
                Some(r.id),
                format!(
                    "type {kind:?}: {}; imported as plain text (the printed image is unaffected)",
                    rec.note.as_deref().unwrap_or("payload not recoverable")
                ),
            );
        }
        let st = stamps(
            &r.created_at,
            &r.updated_at,
            Entity::Static,
            r.id,
            ctx,
            report,
        );
        let owner = map_owner(r.id_owner, Entity::Static, r.id, ctx, report);
        let created_by = map_created_by(r.created_by, Entity::Static, r.id, ctx, report);
        let label = label(&r.filename, "static", r.id, Entity::Static, report);

        report.statics.imported += 1;
        report.static_codes.push(StaticInfo {
            source_id: r.id,
            original_type: kind,
            fidelity: rec.fidelity,
        });
        out.push(ImportQrcode {
            source_table: SourceTable::Static,
            source_id: r.id,
            owner_source_id: owner,
            created_by_source_id: created_by,
            label,
            render,
            kind: QrKind::Static(StaticContent::Text { text: rec.payload }),
            created_at: st.created_at,
            updated_at: st.updated_at,
        });
    }
    out
}

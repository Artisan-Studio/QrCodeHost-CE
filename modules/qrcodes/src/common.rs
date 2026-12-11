//! Shared parsing / helpers for the form handlers.

use axum::response::Response;
use qr_core::{
    Ecc, Error, ImageFormat, KindFilter, Pagination, QrListQuery, QrSortBy, QrcodeId,
    RenderOptions, Result, Rgb, Role, SortDir, TenantContext, User, UserId,
};
use qr_web::{redirect_with_flash, AppState, FlashMessage, WebError};
use std::collections::HashMap;

pub(crate) type Fields = HashMap<String, String>;

pub(crate) const MAX_LABEL: usize = 255;
pub(crate) const MAX_BULK: usize = 200;

pub(crate) fn invalid<T>(msg: &str) -> Result<T> {
    Err(Error::Invalid(msg.to_owned()))
}

/// Trimmed value of a form field ("" when absent).
pub(crate) fn field(f: &Fields, k: &str) -> String {
    f.get(k).map(|v| v.trim().to_owned()).unwrap_or_default()
}

/// Untrimmed value (multi-line text such as messages).
pub(crate) fn raw(f: &Fields, k: &str) -> String {
    f.get(k).cloned().unwrap_or_default()
}

pub(crate) fn query_map(raw: &Option<String>) -> Fields {
    form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

pub(crate) fn parse_label(f: &Fields) -> Result<String> {
    let l = field(f, "label");
    let l = if l.is_empty() {
        field(f, "filename")
    } else {
        l
    };
    if l.is_empty() {
        return invalid("Label is required");
    }
    if l.chars().count() > MAX_LABEL {
        return invalid("Label is too long");
    }
    if l.chars().any(char::is_control) {
        return invalid("Label contains invalid characters");
    }
    Ok(l)
}

pub(crate) fn parse_render(f: &Fields) -> Result<RenderOptions> {
    let fg = Rgb::from_hex(&field(f, "foreground"));
    let bg = Rgb::from_hex(&field(f, "background"));
    let (Some(foreground), Some(background)) = (fg, bg) else {
        return invalid("Colours must be hex values like #000000");
    };
    let ecc = match field(f, "level").to_ascii_uppercase().as_str() {
        "" | "L" => Ecc::L,
        "M" => Ecc::M,
        "Q" => Ecc::Q,
        "H" => Ecc::H,
        _ => return invalid("Unknown precision level"),
    };
    let size: u32 = match field(f, "size").as_str() {
        "" => 300,
        s => s
            .parse()
            .map_err(|_| Error::Invalid("Size must be a number".into()))?,
    };
    if !(100..=1000).contains(&size) {
        return invalid("Size must be between 100 and 1000 px");
    }
    let format = match field(f, "format").to_ascii_lowercase().as_str() {
        "" | "png" => ImageFormat::Png,
        "svg" => ImageFormat::Svg,
        _ => return invalid("Format must be PNG or SVG"),
    };
    Ok(RenderOptions {
        ecc,
        size_px: size as u16,
        foreground,
        background,
        quiet_zone: 2,
        format,
    }
    .with_clamped_size(size))
}

/// PHP rule (`deleteQrcode`): a Super may delete anything; everyone else only
/// codes they own. Shared ("All", no owner) codes are NOT deletable by
/// non-supers, and neither are other users' codes.
pub(crate) fn check_can_delete(ctx: &TenantContext, owner: Option<qr_core::UserId>) -> Result<()> {
    if ctx.is_super() || owner == Some(ctx.actor) {
        return Ok(());
    }
    match owner {
        None => invalid("You cannot delete this qrcode"),
        Some(_) => invalid("You cannot delete this qrcode because it's of another user"),
    }
}

/// What an edit needs from the account's [`qr_core::Entitlements`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// Create or edit a static code.
    Write,
    /// Create or edit a dynamic code.
    WriteDynamic,
}

/// Refuse (as a flash-able `Invalid`) what the account may not do.
pub(crate) async fn ensure_allowed(
    state: &AppState,
    ctx: &TenantContext,
    need: Need,
) -> Result<()> {
    let e = state.entitlements.for_tenant(ctx.tenant_id).await?;
    if e.read_only {
        return invalid(
            "This account is read-only right now, so QR codes can't be created or changed.",
        );
    }
    if need == Need::WriteDynamic && !e.dynamic_codes {
        return invalid("Your plan doesn't include dynamic QR codes.");
    }
    Ok(())
}

/// Refuse creating one more dynamic code when the plan's limit is reached.
pub(crate) async fn ensure_room_for_dynamic(state: &AppState, ctx: &TenantContext) -> Result<()> {
    let Some(max) = state
        .entitlements
        .for_tenant(ctx.tenant_id)
        .await?
        .max_dynamic_codes
    else {
        return Ok(());
    };
    let have = state
        .qrcodes
        .list(
            ctx,
            &QrListQuery {
                kind: KindFilter::Dynamic,
                search: None,
                sort_by: QrSortBy::Id,
                sort_dir: SortDir::Asc,
                page: Pagination {
                    page: 1,
                    per_page: 1,
                },
            },
        )
        .await?
        .total;
    if have >= u64::from(max) {
        return invalid(&format!(
            "Your plan includes {max} dynamic QR codes and you have {have}. \
             Delete one or upgrade your plan to create more."
        ));
    }
    Ok(())
}

pub(crate) fn can_pick_owner(ctx: &TenantContext) -> bool {
    matches!(ctx.role, Role::Super | Role::Admin)
}

/// Users offered by the owner picker. Empty for Members (fixed to self).
pub(crate) async fn owner_candidates(state: &AppState, ctx: &TenantContext) -> Result<Vec<User>> {
    if can_pick_owner(ctx) {
        state.users.list_all(ctx).await
    } else {
        Ok(Vec::new())
    }
}

/// id -> username for the list's owner column. Members only see their own
/// name (they cannot enumerate other users).
pub(crate) async fn owner_names(
    state: &AppState,
    ctx: &TenantContext,
    own_username: &str,
) -> Result<HashMap<i64, String>> {
    let mut m = HashMap::new();
    if can_pick_owner(ctx) {
        for u in state.users.list_all(ctx).await? {
            m.insert(u.id.0, u.username);
        }
    } else {
        m.insert(ctx.actor.0, own_username.to_owned());
    }
    Ok(m)
}

/// Owner for a NEW code. Members are always the owner; Super/Admin pick
/// from the tenant's users (`""` = shared), validated against that list so
/// an owner outside the tenant is inexpressible.
pub(crate) async fn owner_for_create(
    state: &AppState,
    ctx: &TenantContext,
    f: &Fields,
) -> Result<Option<UserId>> {
    if !can_pick_owner(ctx) {
        return Ok(Some(ctx.actor));
    }
    match owner_for_edit(state, ctx, f).await? {
        Some(o) => Ok(o),
        None => Ok(Some(ctx.actor)),
    }
}

/// `None` = leave unchanged (field absent, or the actor may not pick).
pub(crate) async fn owner_for_edit(
    state: &AppState,
    ctx: &TenantContext,
    f: &Fields,
) -> Result<Option<Option<UserId>>> {
    if !can_pick_owner(ctx) {
        return Ok(None);
    }
    let Some(v) = f.get("id_owner") else {
        return Ok(None);
    };
    let v = v.trim();
    if v.is_empty() {
        return Ok(Some(None));
    }
    let id: i64 = v
        .parse()
        .map_err(|_| Error::Invalid("Invalid owner".into()))?;
    let users = state.users.list_all(ctx).await?;
    if users.iter().any(|u| u.id.0 == id) {
        Ok(Some(Some(UserId(id))))
    } else {
        invalid("Invalid owner")
    }
}

pub(crate) fn parse_id(s: &str) -> Result<QrcodeId> {
    s.trim()
        .parse::<i64>()
        .map(QrcodeId)
        .map_err(|_| Error::NotFound)
}

/// `{BASE_URL}/r`, the resolver base passed to `Qrcode::payload`.
pub(crate) fn resolver_base(state: &AppState) -> String {
    format!("{}/r", state.config.base_url.trim_end_matches('/'))
}

/// Host of the platform's own base URL, for "Shared domain (host)" labels.
pub(crate) fn platform_host(state: &AppState) -> String {
    let b = state.config.base_url.trim_end_matches('/');
    b.split_once("://")
        .map_or(b, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or(b)
        .to_owned()
}

/// The tenant's domains a NEW dynamic code may be parked on: only when the
/// plan includes custom domains, and only `Active` ones. Always empty in CE
/// (it never has a domain), which is what keeps the picker out of CE's forms.
pub(crate) async fn usable_domains(
    state: &AppState,
    ctx: &TenantContext,
) -> Result<Vec<qr_core::Domain>> {
    if !state
        .entitlements
        .for_tenant(ctx.tenant_id)
        .await?
        .custom_domains
    {
        return Ok(Vec::new());
    }
    Ok(state
        .domains
        .list(ctx)
        .await?
        .into_iter()
        .filter(|d| d.status == qr_core::DomainStatus::Active)
        .collect())
}

/// The "Manage domains" target for the new-code form: only when the edition
/// configured one and the plan includes custom domains.
pub(crate) async fn manage_domains_url(
    state: &AppState,
    ctx: &TenantContext,
) -> Result<Option<String>> {
    let Some(url) = state.config.manage_domains_url.clone() else {
        return Ok(None);
    };
    let entitled = state
        .entitlements
        .for_tenant(ctx.tenant_id)
        .await?
        .custom_domains;
    Ok(entitled.then_some(url))
}

/// Domain for a NEW code from the form's `domain_id` ("" = shared domain).
/// Anything that is not one of the tenant's usable domains is `Invalid`.
pub(crate) async fn domain_for_create(
    state: &AppState,
    ctx: &TenantContext,
    f: &Fields,
) -> Result<Option<qr_core::DomainId>> {
    let v = field(f, "domain_id");
    if v.is_empty() {
        return Ok(None);
    }
    if v == crate::view::MANAGE_DOMAINS_VALUE {
        // The "Manage domains" option navigates with JavaScript; without it
        // the form would submit this value.
        return invalid("Choose one of your active domains, or use the Manage domains link");
    }
    let id: i64 = v
        .parse()
        .map_err(|_| Error::Invalid("Invalid domain".into()))?;
    if usable_domains(state, ctx)
        .await?
        .iter()
        .any(|d| d.id.0 == id)
    {
        Ok(Some(qr_core::DomainId(id)))
    } else {
        invalid("Choose one of your active domains")
    }
}

/// THE place that turns a code into the string encoded in its image (and so
/// the link people scan). Every caller (image, download, cache purge, ...)
/// goes through here, so a code parked on a custom domain can never show the
/// platform URL somewhere: `https://{fqdn}/{identifier}` for a code with a
/// domain, `{BASE_URL}/r/{identifier}` otherwise (and for static codes).
pub(crate) async fn payload_of(
    state: &AppState,
    ctx: &TenantContext,
    code: &qr_core::Qrcode,
) -> Result<String> {
    let fqdn = match &code.kind {
        qr_core::QrKind::Dynamic(d) => match d.domain_id {
            // Looked up in the code's own tenant; a missing row is a data
            // error and must not silently print the platform URL.
            Some(id) => Some(
                state
                    .domains
                    .get(ctx, id)
                    .await?
                    .ok_or_else(|| {
                        Error::Storage(format!("domain {id} of code {} missing", code.id))
                    })?
                    .fqdn,
            ),
            None => None,
        },
        qr_core::QrKind::Static(_) => None,
    };
    Ok(code.payload_on(&resolver_base(state), fqdn.as_deref()))
}

/// Rendered bytes for `payload`/`opts`, via the artifact cache (keyed by a
/// content hash, never by anything user-controlled). Cache failures are
/// logged and never fail the request.
pub(crate) async fn render_cached(
    state: &AppState,
    ctx: &TenantContext,
    payload: &str,
    opts: &RenderOptions,
) -> Result<Vec<u8>> {
    let key = qr_render::artifact_key(payload, opts);
    match state.artifacts.get_cached(ctx, &key).await {
        Ok(Some(b)) => return Ok(b),
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "artifact cache read failed"),
    }
    let renderer = state.renderer.clone();
    let (p, o) = (payload.to_owned(), *opts);
    let bytes = tokio::task::spawn_blocking(move || renderer.render(&p, &o))
        .await
        .map_err(|e| Error::Storage(format!("render task failed: {e}")))??;
    if let Err(e) = state.artifacts.put_cached(ctx, &key, &bytes).await {
        tracing::warn!(error = %e, "artifact cache write failed");
    }
    Ok(bytes)
}

/// Drop the cached image of `code` (best effort: a failure is logged, never
/// surfaced; the cache is derived data and a stale entry is only wasted disk).
pub(crate) async fn purge_artifact(state: &AppState, ctx: &TenantContext, code: &qr_core::Qrcode) {
    let payload = match payload_of(state, ctx, code).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "artifact cache purge skipped");
            return;
        }
    };
    let key = qr_render::artifact_key(&payload, &code.render);
    if let Err(e) = state.artifacts.delete_cached(ctx, &key).await {
        tracing::warn!(error = %e, "artifact cache purge failed");
    }
}

/// After an edit: drop the old image if the edit changed what is rendered.
pub(crate) async fn purge_if_changed(
    state: &AppState,
    ctx: &TenantContext,
    old: &qr_core::Qrcode,
    new: &qr_core::Qrcode,
) {
    let (Ok(old_p), Ok(new_p)) = (
        payload_of(state, ctx, old).await,
        payload_of(state, ctx, new).await,
    ) else {
        return;
    };
    if qr_render::artifact_key(&old_p, &old.render) != qr_render::artifact_key(&new_p, &new.render)
    {
        purge_artifact(state, ctx, old).await;
    }
}

/// For form POSTs: bad input goes back to the form with a flash message
/// (the PHP flow); every other error maps through `WebError`.
pub(crate) fn back_on_invalid(
    back: &str,
    r: Result<Response>,
) -> std::result::Result<Response, WebError> {
    match r {
        Ok(resp) => Ok(resp),
        Err(Error::Invalid(m)) => Ok(redirect_with_flash(back, FlashMessage::failure(m))),
        Err(e) => Err(WebError(e)),
    }
}

/// ASCII-only, filesystem/header-safe base name derived from a label.
pub(crate) fn sanitize_filename(label: &str) -> String {
    let mut out = String::new();
    let mut last_us = false;
    for c in label.chars() {
        let c = if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
            c
        } else {
            '_'
        };
        if c == '_' {
            if last_us {
                continue;
            }
            last_us = true;
        } else {
            last_us = false;
        }
        out.push(c);
        if out.len() >= 64 {
            break;
        }
    }
    let out = out.trim_matches(|c| c == '_' || c == '.').to_owned();
    if out.is_empty() {
        "qrcode".to_owned()
    } else {
        out
    }
}

pub(crate) fn ext(f: ImageFormat) -> &'static str {
    match f {
        ImageFormat::Png => "png",
        ImageFormat::Svg => "svg",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_are_ascii_and_safe() {
        assert_eq!(sanitize_filename("My QR / code"), "My_QR_code");
        assert_eq!(sanitize_filename("../../etc/passwd"), "etc_passwd");
        assert_eq!(sanitize_filename("\"; rm -rf\r\n"), "rm_-rf");
        assert_eq!(sanitize_filename("日本語"), "qrcode");
        assert_eq!(sanitize_filename(""), "qrcode");
        assert!(sanitize_filename(&"a".repeat(500)).len() <= 64);
    }

    #[test]
    fn render_options_validated() {
        let mut f = Fields::new();
        f.insert("foreground".into(), "#112233".into());
        f.insert("background".into(), "ffffff".into());
        f.insert("level".into(), "H".into());
        f.insert("size".into(), "400".into());
        f.insert("format".into(), "svg".into());
        let o = parse_render(&f).unwrap();
        assert_eq!(
            (o.ecc, o.size_px, o.format),
            (Ecc::H, 400, ImageFormat::Svg)
        );
        for (k, v) in [
            ("foreground", "red"),
            ("size", "5000"),
            ("size", "abc"),
            ("level", "Z"),
            ("format", "gif"),
        ] {
            let mut g = f.clone();
            g.insert(k.into(), v.into());
            assert!(
                matches!(parse_render(&g), Err(Error::Invalid(_))),
                "{k}={v}"
            );
        }
    }

    #[test]
    fn label_rules() {
        let mut f = Fields::new();
        assert!(parse_label(&f).is_err());
        f.insert("label".into(), "a\u{0}b".into());
        assert!(parse_label(&f).is_err());
        f.insert("label".into(), "  ok  ".into());
        assert_eq!(parse_label(&f).unwrap(), "ok");
    }
}

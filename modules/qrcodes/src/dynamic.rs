//! Dynamic QR codes: add / edit / delete. The image encodes the resolver
//! URL (`{BASE_URL}/r/{identifier}`, or `https://{domain}/{identifier}` for
//! a code parked on a custom domain), so editing target/state/label never
//! changes the encoded image.

use crate::common::*;
use crate::view::*;
use axum::extract::{Form, Path, RawQuery, State};
use axum::response::{IntoResponse, Response};
use maud::{html, Markup};
use qr_core::{
    Dynamic, Error, Identifier, KindFilter, NewQrcode, QrKind, QrState, Qrcode, QrcodePatch, Result,
};
use qr_web::{
    redirect_with_flash, AppState, AuthContext, FlashMessage, PageContext, WebError, WebResult,
};
use url::Url;

const IDENTIFIER_ATTEMPTS: usize = 5;
const MAX_LINK: usize = 2048;

/// http/https only, with a host: `javascript:`, `data:` etc. are rejected.
pub(crate) fn parse_link(s: &str) -> Result<Url> {
    let s = s.trim();
    if s.is_empty() || s.len() > MAX_LINK {
        return invalid("URL is required (max 2048 characters)");
    }
    let u = Url::parse(s).map_err(|_| Error::Invalid("URL is not valid".into()))?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return invalid("Only http:// and https:// URLs are allowed");
    }
    Ok(u)
}

fn parse_state(f: &Fields) -> Result<Option<QrState>> {
    match field(f, "state").to_ascii_lowercase().as_str() {
        "" => Ok(None),
        "enable" | "enabled" => Ok(Some(QrState::Enabled)),
        "disable" | "disabled" => Ok(Some(QrState::Disabled)),
        _ => invalid("Invalid state"),
    }
}

pub(crate) async fn form(
    State(state): State<AppState>,
    page: PageContext,
    RawQuery(raw): RawQuery,
) -> WebResult<Markup> {
    let q = query_map(&raw);
    let ctx = &page.auth.ctx;
    let owners = owner_candidates(&state, ctx).await?;
    let can_pick = can_pick_owner(ctx);

    let usable = usable_domains(&state, ctx).await?;
    let manage_url = manage_domains_url(&state, ctx).await?;
    let platform_host = platform_host(&state);
    let editing = q.get("edit").map(String::as_str) == Some("true");
    if !editing {
        let body = html! {
            div class="col-sm-4" {
                (text_input("URL", "link", "url", "", "https://example.com", true))
            }
            div class="col-sm-4" {
                div class="form-group" {
                    label { "Redirect identifier" }
                    p { "It will be automatically generated" }
                }
            }
            (domain_select(&usable, &platform_host, manage_url.as_deref()))
            (common_fields(&CommonValues::default(), can_pick, &owners, None))
        };
        let card = form_card(
            "Enter the requested data",
            "/dynamic_qrcode",
            page.csrf_input(),
            body,
            &track_props("dynamic", "create", None),
        );
        return Ok(page.render("Add Qr code", card));
    }

    let id = parse_id(q.get("id").map(String::as_str).unwrap_or(""))?;
    let code = state.qrcodes.get(ctx, id).await?.ok_or(Error::NotFound)?;
    let QrKind::Dynamic(d) = &code.kind else {
        return Err(Error::NotFound.into());
    };
    let values = CommonValues {
        label: code.label.clone(),
        owner: code.owner_user_id,
        render: code.render,
    };
    let enabled = d.state == QrState::Enabled;
    // Shown whenever domains are in play for this tenant or the code is on one.
    let domain_shown = match d.domain_id {
        Some(id) => Some(
            state
                .domains
                .get(ctx, id)
                .await?
                .map(|dom| dom.fqdn)
                .unwrap_or_else(|| "(unknown domain)".into()),
        ),
        None if !usable.is_empty() => Some(format!("Shared domain ({platform_host})")),
        None => None,
    };
    let body = html! {
        div class="col-sm-4" {
            div class="form-group" {
                label for="identifier" { "Redirect identifier" }
                input type="text" id="identifier" value=(d.identifier.0) class="form-control" readonly;
            }
        }
        @if let Some(shown) = &domain_shown { (domain_readonly(shown)) }
        div class="col-sm-4" {
            (text_input("URL", "link", "url", d.target.as_str(), "Link", true))
        }
        div class="col-sm-4" {
            label { "Redirect to url *" }
            div class="form-group" {
                label class="radio-inline" {
                    input type="radio" name="state" value="enable" checked[enabled] required; " Enable"
                }
                " "
                label class="radio-inline" {
                    input type="radio" name="state" value="disable" checked[!enabled] required; " Disable"
                }
            }
        }
        (common_fields(
            &values, can_pick, &owners,
            Some("N.B. Changing the label, URL or state does NOT change the printed QR code; only the colours, size, precision and format do."),
        ))
        div class="col-sm-4" {
            label { "Current image" }
            div { img src=(format!("/qrcodes/{}/image", code.id)) width="150" height="150" alt="QR code"; }
        }
    };
    let card = form_card(
        "Enter the requested data",
        &format!("/dynamic_qrcode/{}", code.id),
        page.csrf_input(),
        body,
        &track_props("dynamic", "edit", None),
    );
    Ok(page.render("Edit Qr code", card))
}

pub(crate) async fn create(
    State(state): State<AppState>,
    auth: AuthContext,
    Form(f): Form<Fields>,
) -> WebResult<Response> {
    back_on_invalid("/dynamic_qrcode", create_inner(&state, &auth, &f).await)
}

async fn create_inner(state: &AppState, auth: &AuthContext, f: &Fields) -> Result<Response> {
    let ctx = &auth.ctx;
    ensure_allowed(state, ctx, Need::WriteDynamic).await?;
    ensure_room_for_dynamic(state, ctx).await?;
    let label = parse_label(f)?;
    let target = parse_link(&field(f, "link"))?;
    let state_v = parse_state(f)?.unwrap_or(QrState::Enabled);
    let render = parse_render(f)?;
    let owner = owner_for_create(state, ctx, f).await?;
    let domain_id = domain_for_create(state, ctx, f).await?;

    for _ in 0..IDENTIFIER_ATTEMPTS {
        let new = NewQrcode {
            owner_user_id: owner,
            label: label.clone(),
            render,
            kind: QrKind::Dynamic(Dynamic {
                identifier: Identifier::generate(),
                domain_id,
                target: target.clone(),
                state: state_v,
                scan_count: 0,
            }),
        };
        match state.qrcodes.create(ctx, new).await {
            Ok(_) => {
                return Ok(redirect_with_flash(
                    "/dynamic_qrcodes",
                    FlashMessage::success("Qr code created"),
                ))
            }
            Err(Error::Conflict(_)) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(Error::Conflict(
        "Could not allocate a unique identifier, please try again".into(),
    ))
}

pub(crate) async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Form(f): Form<Fields>,
) -> WebResult<Response> {
    let id = parse_id(&id)?;
    let back = format!("/dynamic_qrcode?edit=true&id={id}");
    back_on_invalid(&back, update_inner(&state, &auth, id, &f).await)
}

async fn update_inner(
    state: &AppState,
    auth: &AuthContext,
    id: qr_core::QrcodeId,
    f: &Fields,
) -> Result<Response> {
    let ctx = &auth.ctx;
    let existing = state.qrcodes.get(ctx, id).await?.ok_or(Error::NotFound)?;
    if !matches!(existing.kind, QrKind::Dynamic(_)) {
        return Err(Error::NotFound);
    }
    ensure_allowed(state, ctx, Need::WriteDynamic).await?;
    // A code's domain is printed into its image: it never changes. The edit
    // form shows it disabled (so not submitted); a crafted value that names
    // another domain is refused rather than silently ignored.
    if let Some(v) = f.get("domain_id") {
        let current = match &existing.kind {
            QrKind::Dynamic(d) => d.domain_id.map(|i| i.0.to_string()).unwrap_or_default(),
            _ => String::new(),
        };
        if v.trim() != current {
            return invalid("The domain of a code can't be changed");
        }
    }
    let patch = QrcodePatch {
        label: Some(parse_label(f)?),
        owner_user_id: owner_for_edit(state, ctx, f).await?,
        render: Some(parse_render(f)?),
        target: Some(parse_link(&field(f, "link"))?),
        state: parse_state(f)?,
        static_content: None,
    };
    let updated = state.qrcodes.update(ctx, id, patch).await?;
    purge_if_changed(state, ctx, &existing, &updated).await;
    Ok(redirect_with_flash(
        "/dynamic_qrcodes",
        FlashMessage::success("Qr code updated"),
    ))
}

pub(crate) async fn delete(
    State(state): State<AppState>,
    auth: AuthContext,
    Form(f): Form<Fields>,
) -> WebResult<Response> {
    delete_kind(&state, &auth, &f, KindFilter::Dynamic, "/dynamic_qrcodes").await
}

/// Shared by the dynamic and static delete endpoints.
pub(crate) async fn delete_kind(
    state: &AppState,
    auth: &AuthContext,
    f: &Fields,
    kind: KindFilter,
    back: &str,
) -> WebResult<Response> {
    let id = parse_id(&field(f, "del_id"))?;
    let code: Qrcode = state
        .qrcodes
        .get(&auth.ctx, id)
        .await?
        .ok_or(WebError(Error::NotFound))?;
    if kind_of(&code) != kind {
        return Err(Error::NotFound.into());
    }
    if let Err(Error::Invalid(m)) = check_can_delete(&auth.ctx, code.owner_user_id) {
        return Ok(redirect_with_flash(back, FlashMessage::failure(m)));
    }
    state.qrcodes.delete(&auth.ctx, id).await?;
    purge_artifact(state, &auth.ctx, &code).await;
    Ok(redirect_with_flash(back, FlashMessage::success("Qr code deleted")).into_response())
}

pub(crate) fn kind_of(c: &Qrcode) -> KindFilter {
    match c.kind {
        QrKind::Dynamic(_) => KindFilter::Dynamic,
        QrKind::Static(_) => KindFilter::Static,
    }
}

//! Markup shared by the dynamic and static pages. Everything user-derived
//! goes through maud's escaping; `PreEscaped` is only used for constant
//! script text.

use maud::{html, Markup, PreEscaped};
use qr_core::{Ecc, ImageFormat, RenderOptions, User, UserId};

/// Values shown in the common fields of the add/edit forms.
pub(crate) struct CommonValues {
    pub label: String,
    pub owner: Option<UserId>,
    pub render: RenderOptions,
}

impl Default for CommonValues {
    fn default() -> Self {
        CommonValues {
            label: String::new(),
            owner: None,
            render: RenderOptions {
                size_px: 300,
                ..RenderOptions::default()
            },
        }
    }
}

pub(crate) fn text_input(
    label: &str,
    name: &str,
    kind: &str,
    value: &str,
    placeholder: &str,
    required: bool,
) -> Markup {
    html! {
        div class="form-group" {
            label for=(name) { (label) @if required { " *" } }
            input type=(kind) name=(name) id=(name) value=(value) placeholder=(placeholder)
                class="form-control" required[required];
        }
    }
}

/// Foreground / background / precision / size / format.
pub(crate) fn render_fields(r: &RenderOptions) -> Markup {
    let mut sizes: Vec<u16> = (1..=10).map(|i| i * 100).collect();
    if !sizes.contains(&r.size_px) {
        sizes.push(r.size_px);
        sizes.sort_unstable();
    }
    let hex = |c: qr_core::Rgb| format!("#{}", c.to_hex());
    html! {
        div class="col-sm-12 mb-2" {
            div class="row" {
                div class="col-6 col-md-3" {
                    label for="foreground" { "Foreground *" }
                    div class="input-group my-colorpicker2" {
                        div class="input-group-prepend" {
                            span class="input-group-text" { i class="fa fa-qrcode" {} }
                        }
                        input type="text" class="form-control" id="foreground" name="foreground"
                            value=(hex(r.foreground)) required pattern="#?[0-9a-fA-F]{6}";
                    }
                }
                div class="col-6 col-md-3" {
                    label for="background" { "Background *" }
                    div class="input-group my-colorpicker2" {
                        div class="input-group-prepend" {
                            span class="input-group-text" { i class="fa fa-qrcode" {} }
                        }
                        input type="text" class="form-control" id="background" name="background"
                            value=(hex(r.background)) required pattern="#?[0-9a-fA-F]{6}";
                    }
                }
                div class="col-6 col-md-2" {
                    label for="level" { "Precision" }
                    select name="level" id="level" class="form-control" {
                        option value="L" selected[r.ecc == Ecc::L] { "L - Smallest" }
                        option value="M" selected[r.ecc == Ecc::M] { "M - Medium" }
                        option value="Q" selected[r.ecc == Ecc::Q] { "Q - High" }
                        option value="H" selected[r.ecc == Ecc::H] { "H - Best" }
                    }
                }
                div class="col-6 col-md-2" {
                    label for="size" { "Size (px)" }
                    select name="size" id="size" class="form-control" {
                        @for s in &sizes {
                            option value=(s) selected[*s == r.size_px] { (s) }
                        }
                    }
                }
                div class="col-6 col-md-2" {
                    label for="format" { "Format *" }
                    select name="format" id="format" class="form-control" required {
                        option value="png" selected[r.format == ImageFormat::Png] { "PNG" }
                        option value="svg" selected[r.format == ImageFormat::Svg] { "SVG" }
                    }
                }
            }
        }
    }
}

/// Owner picker for Super/Admin; nothing for Members (fixed to self by the
/// handler, never trusted from the form).
pub(crate) fn owner_field(can_pick: bool, owners: &[User], selected: Option<UserId>) -> Markup {
    if !can_pick {
        return html! {};
    }
    html! {
        div class="col-sm-4" {
            div class="form-group" {
                label for="id_owner" { "Owner *" }
                select name="id_owner" id="id_owner" class="form-control" {
                    option value="" selected[selected.is_none()] { "All" }
                    @for u in owners {
                        option value=(u.id.0) selected[selected == Some(u.id)] { (u.username) }
                    }
                }
            }
        }
    }
}

pub(crate) fn label_field(value: &str, note: Option<&str>) -> Markup {
    html! {
        div class="col-sm-4" {
            div class="form-group" {
                label for="label" { "Label *" }
                @if let Some(n) = note { p { (n) } }
                input type="text" name="label" id="label" value=(value) maxlength="255"
                    placeholder="My first Qrcode" class="form-control" required;
            }
        }
    }
}

/// Label, owner and render options (the part shared by every add/edit form).
pub(crate) fn common_fields(
    v: &CommonValues,
    can_pick: bool,
    owners: &[User],
    label_note: Option<&str>,
) -> Markup {
    html! {
        (render_fields(&v.render))
        (label_field(&v.label, label_note))
        (owner_field(can_pick, owners, v.owner))
    }
}

/// Initialises the colour pickers once jQuery (loaded at the end of body)
/// is available. Constant text, no user data.
pub(crate) fn colorpicker_script() -> Markup {
    html! {
        script {
            (PreEscaped(
                "window.addEventListener('load',function(){if(!window.jQuery||!jQuery.fn.colorpicker)return;\
                 jQuery('.my-colorpicker2').colorpicker();\
                 jQuery('.my-colorpicker2').on('colorpickerChange',function(e){\
                 jQuery('.my-colorpicker2 .fa-square').css('color',e.color.toString());});});"
            ))
        }
    }
}

/// Custom properties for the "Code form submitted" analytics event.
pub(crate) fn track_props(kind: &str, action: &str, ty: Option<&str>) -> String {
    match ty {
        Some(ty) => format!(r#"{{"kind":"{kind}","action":"{action}","type":"{ty}"}}"#),
        None => format!(r#"{{"kind":"{kind}","action":"{action}"}}"#),
    }
}

/// `track_props` from [`track_props`]; the form sends "Code form submitted"
/// when analytics are on (see `qr_web::layout::TRACK_JS`).
pub(crate) fn form_card(
    title: &str,
    action: &str,
    csrf: Markup,
    body: Markup,
    track_props: &str,
) -> Markup {
    html! {
        div class="card card-primary" {
            div class="card-header" { h3 class="card-title" { (title) } }
            form class="form" action=(action) method="post"
                data-track="Code form submitted" data-track-props=(track_props) {
                (csrf)
                div class="card-body" { (body) }
                div class="card-footer" { button type="submit" class="btn btn-primary" { "Submit" } }
            }
        }
        (colorpicker_script())
    }
}

/// Value of the dropdown's last option, which only navigates (never submitted
/// as a real choice).
pub(crate) const MANAGE_DOMAINS_VALUE: &str = "__manage_domains";

/// "Domain" picker of the NEW dynamic code form: the shared platform domain
/// first, then the tenant's usable ones, then (when the edition has a domains
/// page, `manage_url`) a "Manage domains" option and link. Renders nothing
/// without any usable domain and without a page to send people to.
pub(crate) fn domain_select(
    domains: &[qr_core::Domain],
    platform_host: &str,
    manage_url: Option<&str>,
) -> Markup {
    if domains.is_empty() && manage_url.is_none() {
        return html! {};
    }
    html! {
        div class="col-sm-4" {
            div class="form-group" {
                label for="domain_id" { "Domain" }
                select name="domain_id" id="domain_id" class="form-control"
                    data-manage-url=[manage_url]
                    onchange=[manage_url.map(|_| format!(
                        "if(this.value==='{MANAGE_DOMAINS_VALUE}'){{location.href=this.dataset.manageUrl;}}"
                    ))] {
                    option value="" selected { "Shared domain (" (platform_host) ")" }
                    @for d in domains {
                        option value=(d.id.0) { (d.fqdn) }
                    }
                    @if manage_url.is_some() {
                        option value=(MANAGE_DOMAINS_VALUE) { "Manage domains\u{2026}" }
                    }
                }
                small class="form-text text-muted" {
                    "Fixed once the code is created, because it is printed into the image."
                    @if let Some(url) = manage_url {
                        " " a href=(url) { "Manage domains" }
                    }
                }
            }
        }
    }
}

/// The same field on EDIT: read-only, and never submitted (disabled).
pub(crate) fn domain_readonly(shown: &str) -> Markup {
    html! {
        div class="col-sm-4" {
            div class="form-group" {
                label for="domain_shown" { "Domain" }
                input type="text" id="domain_shown" value=(shown) class="form-control" disabled;
                small class="form-text text-muted" {
                    "Can't be changed on a code that may already be printed."
                }
            }
        }
    }
}

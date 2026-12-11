//! Static QR codes: type picker, one form per content type, create, edit
//! (label / owner / render options) and delete.
//!
//! Editing the *content* of a static code is not offered (the PHP app did
//! not either: its edit form only had filename + owner).

use crate::common::*;
use crate::data::{COUNTRY_CODES, TIMEZONES};
use crate::dynamic::{delete_kind, kind_of};
use crate::view::*;
use axum::extract::{Form, Path, RawQuery, State};
use axum::response::Response;
use maud::{html, Markup, PreEscaped};
use qr_core::{
    Error, KindFilter, NewQrcode, QrKind, QrcodePatch, Result, StaticContent, VCardFields,
};
use qr_web::{redirect_with_flash, AppState, AuthContext, FlashMessage, PageContext, WebResult};

/// (url slug, title, font-awesome icon classes)
const TYPES: &[(&str, &str, &str)] = &[
    ("text", "Text", "fas fa-align-left"),
    ("email", "Email", "far fa-envelope"),
    ("phone", "Phone", "fas fa-phone-volume"),
    ("sms", "Sms", "far fa-comments"),
    ("whatsapp", "Whatsapp", "fab fa-whatsapp"),
    ("skype", "Skype", "fab fa-skype"),
    ("location", "Location", "fas fa-map-marker-alt"),
    ("vcard", "Vcard", "far fa-address-card"),
    ("event", "Event", "fas fa-calendar-alt"),
    ("bookmark", "Bookmark", "far fa-bookmark"),
    ("wifi", "Wifi", "fas fa-wifi"),
    ("paypal", "Paypal", "fab fa-paypal"),
    ("bitcoin", "Bitcoin", "fab fa-bitcoin"),
    ("2fa", "2FA", "fa fa-key"),
];

fn type_info(slug: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    TYPES.iter().find(|t| t.0 == slug)
}

/// Build the typed content from the posted fields (field names as in the
/// PHP forms) and run the core validation.
pub(crate) fn build_content(slug: &str, f: &Fields) -> Result<StaticContent> {
    let s = |k: &str| field(f, k);
    let content = match slug {
        "text" => StaticContent::Text {
            text: raw(f, "text"),
        },
        "email" => StaticContent::Email {
            email: s("email"),
            subject: s("subject"),
            message: raw(f, "message"),
        },
        "phone" => StaticContent::Phone {
            country_code: s("country_code"),
            phone_number: s("phone_number"),
        },
        "sms" => StaticContent::Sms {
            country_code: s("country_code"),
            phone_number: s("phone_number"),
            message: raw(f, "message"),
        },
        "whatsapp" => StaticContent::Whatsapp {
            country_code: s("country_code"),
            phone_number: s("phone_number"),
            message: raw(f, "message"),
        },
        "skype" => StaticContent::Skype {
            skype_username: s("skype_username"),
        },
        "location" => StaticContent::Location {
            latitude: s("latitude")
                .parse()
                .map_err(|_| Error::Invalid("latitude: not a number".into()))?,
            longitude: s("longitude")
                .parse()
                .map_err(|_| Error::Invalid("longitude: not a number".into()))?,
        },
        "vcard" => StaticContent::VCard(Box::new(VCardFields {
            full_name: s("full_name"),
            nickname: s("nickname"),
            email: s("email"),
            website: s("website"),
            phone: s("phone"),
            home_phone: s("home_phone"),
            work_phone: s("work_phone"),
            company: s("company"),
            role: s("role"),
            categories: s("categories"),
            note: s("note"),
            photo: s("photo"),
            address: s("address"),
            city: s("city"),
            post_code: s("post_code"),
            state: s("state"),
        })),
        "event" => StaticContent::Event {
            title: s("title"),
            start: s("start"),
            end: s("end"),
            timezone: s("timezone"),
            location: s("location"),
            description: s("description"),
            url: s("url"),
        },
        "bookmark" => StaticContent::Bookmark {
            url: s("url"),
            title: s("title"),
        },
        "wifi" => StaticContent::Wifi {
            encryption: s("encryption"),
            ssid: s("ssid"),
            password: raw(f, "password"),
        },
        "paypal" => StaticContent::Paypal {
            payment_type: s("payment_type"),
            email: s("email"),
            item_name: s("item_name"),
            item_id: s("item_id"),
            amount: s("amount"),
            currency: s("currency"),
            shipping: s("shipping"),
            tax_rate: s("tax_rate"),
        },
        "bitcoin" => StaticContent::Bitcoin {
            address: s("address"),
            amount: s("amount"),
            label: s("label"),
            message: s("message"),
        },
        "2fa" => StaticContent::TwoFa {
            algorithm: if f.contains_key("algorithms") {
                s("algorithms")
            } else {
                s("algorithm")
            },
            secret: s("secret"),
            label: s("label"),
            issuer: s("issuer"),
        },
        _ => return Err(Error::NotFound),
    };
    content.validate()?;
    Ok(content)
}

// ---- pages ---------------------------------------------------------------

pub(crate) async fn index(
    State(state): State<AppState>,
    page: PageContext,
    RawQuery(raw): RawQuery,
) -> WebResult<Markup> {
    let q = query_map(&raw);
    if q.get("edit").map(String::as_str) == Some("true") {
        return edit_form(&state, page, &q).await;
    }
    let content = html! {
        div class="card card-primary" {
            div class="card-header" { h3 class="card-title" { "Choose the type of Qr code" } }
            div class="card-body" {
                div class="row" {
                    @for (slug, title, icon) in TYPES {
                        div class="col-6 col-md-3 mb-3" {
                            a href=(format!("/static_qrcode/new/{slug}")) class="btn btn-block btn-outline-primary btn-lg" {
                                (title) " " i class=(icon) {}
                            }
                        }
                    }
                }
            }
        }
    };
    Ok(page.render("Add Qr code", content))
}

async fn edit_form(state: &AppState, page: PageContext, q: &Fields) -> WebResult<Markup> {
    let ctx = &page.auth.ctx;
    let id = parse_id(q.get("id").map(String::as_str).unwrap_or(""))?;
    let code = state.qrcodes.get(ctx, id).await?.ok_or(Error::NotFound)?;
    let QrKind::Static(content) = &code.kind else {
        return Err(Error::NotFound.into());
    };
    let owners = owner_candidates(state, ctx).await?;
    let values = CommonValues {
        label: code.label.clone(),
        owner: code.owner_user_id,
        render: code.render,
    };
    let body = html! {
        (common_fields(
            &values, can_pick_owner(ctx), &owners,
            Some("N.B. You can change the label, owner and appearance. The encoded content of a static code cannot be changed; create a new code instead."),
        ))
        div class="col-sm-4" {
            label { "Type" } p { (content.content_type()) }
            label { "Current image" }
            div { img src=(format!("/qrcodes/{}/image", code.id)) width="150" height="150" alt="QR code"; }
        }
    };
    let card = form_card(
        "Enter the requested data",
        &format!("/static_qrcode/{}", code.id),
        page.csrf_input(),
        body,
        &track_props("static", "edit", None),
    );
    Ok(page.render("Edit Qr code", card))
}

pub(crate) async fn new_form(
    State(state): State<AppState>,
    page: PageContext,
    Path(ty): Path<String>,
) -> WebResult<Markup> {
    let (slug, title, _) = type_info(&ty).ok_or(Error::NotFound)?;
    let ctx = &page.auth.ctx;
    let owners = owner_candidates(&state, ctx).await?;
    let body = html! {
        (common_fields(&CommonValues::default(), can_pick_owner(ctx), &owners, None))
        (type_fields(slug))
    };
    let card = form_card(
        &format!("{title}: enter the requested data"),
        &format!("/static_qrcode/new/{slug}"),
        page.csrf_input(),
        body,
        &track_props("static", "create", Some(slug)),
    );
    let extra = if *slug == "event" {
        event_script()
    } else {
        html! {}
    };
    Ok(page.render(&format!("Add {title} Qr code"), html! { (card) (extra) }))
}

pub(crate) async fn create(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(ty): Path<String>,
    Form(f): Form<Fields>,
) -> WebResult<Response> {
    let (slug, _, _) = type_info(&ty).ok_or(Error::NotFound)?;
    let back = format!("/static_qrcode/new/{slug}");
    back_on_invalid(&back, create_inner(&state, &auth, slug, &f).await)
}

async fn create_inner(
    state: &AppState,
    auth: &AuthContext,
    slug: &str,
    f: &Fields,
) -> Result<Response> {
    let ctx = &auth.ctx;
    ensure_allowed(state, ctx, Need::Write).await?;
    let label = parse_label(f)?;
    let render = parse_render(f)?;
    let content = build_content(slug, f)?;
    let owner = owner_for_create(state, ctx, f).await?;
    // Reject content the QR format cannot hold now (not as a broken image
    // later); also warms the artifact cache.
    render_cached(state, ctx, &content.payload(), &render).await?;
    state
        .qrcodes
        .create(
            ctx,
            NewQrcode {
                owner_user_id: owner,
                label,
                render,
                kind: QrKind::Static(content),
            },
        )
        .await?;
    Ok(redirect_with_flash(
        "/static_qrcodes",
        FlashMessage::success("Qr code created"),
    ))
}

pub(crate) async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    Form(f): Form<Fields>,
) -> WebResult<Response> {
    let id = parse_id(&id)?;
    let back = format!("/static_qrcode?edit=true&id={id}");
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
    if kind_of(&existing) != KindFilter::Static {
        return Err(Error::NotFound);
    }
    ensure_allowed(state, ctx, Need::Write).await?;
    let patch = QrcodePatch {
        label: Some(parse_label(f)?),
        owner_user_id: owner_for_edit(state, ctx, f).await?,
        render: Some(parse_render(f)?),
        ..QrcodePatch::default()
    };
    let updated = state.qrcodes.update(ctx, id, patch).await?;
    purge_if_changed(state, ctx, &existing, &updated).await;
    Ok(redirect_with_flash(
        "/static_qrcodes",
        FlashMessage::success("Qr code updated"),
    ))
}

pub(crate) async fn delete(
    State(state): State<AppState>,
    auth: AuthContext,
    Form(f): Form<Fields>,
) -> WebResult<Response> {
    delete_kind(&state, &auth, &f, KindFilter::Static, "/static_qrcodes").await
}

// ---- per-type fields -------------------------------------------------------

fn country_select() -> Markup {
    html! {
        select name="country_code" class="form-control" required {
            @for (i, (code, label)) in COUNTRY_CODES.iter().enumerate().take(2) {
                option value=(code) selected[i == 0] { (label) }
            }
            optgroup label="Other countries" {
                @for (code, label) in COUNTRY_CODES.iter().skip(2) {
                    option value=(code) { (label) }
                }
            }
        }
    }
}

fn timezone_select() -> Markup {
    html! {
        select name="timezone" class="form-control" required {
            @for (group, names) in TIMEZONES {
                optgroup label=(group) {
                    @for n in *names {
                        option value=(n) selected[*n == "Europe/Rome"] { (n) }
                    }
                }
            }
        }
    }
}

fn col(width: &str, inner: Markup) -> Markup {
    html! { div class=(format!("col-6 col-md-{width}")) { (inner) } }
}

fn group(label: &str, required: bool, control: Markup) -> Markup {
    html! {
        div class="form-group" {
            label { (label) @if required { " *" } }
            (control)
        }
    }
}

fn inp(name: &str, kind: &str, placeholder: &str, required: bool) -> Markup {
    html! { input type=(kind) name=(name) placeholder=(placeholder) class="form-control" required[required]; }
}

fn area(name: &str, required: bool) -> Markup {
    html! { textarea class="form-control" name=(name) rows="5" required[required] {} }
}

fn row(cols: Markup) -> Markup {
    html! { div class="col-sm-12 mb-2" { div class="row" { (cols) } } }
}

fn type_fields(slug: &str) -> Markup {
    match slug {
        "text" => html! {
            div class="col-sm-6" { (group("Text", true, area("text", true))) }
        },
        "email" => html! {
            (row(html! {
                (col("3", group("Send to", true, inp("email", "email", "E-mail", true))))
                (col("3", group("Subject", false, inp("subject", "text", "", false))))
            }))
            div class="col-sm-6" { (group("Message", true, area("message", true))) }
        },
        "phone" => html! {
            (row(html! {
                (col("3", group("Country Code", true, country_select())))
                (col("3", group("Phone number", true, inp("phone_number", "text", "", true))))
            }))
        },
        "sms" | "whatsapp" => html! {
            (row(html! {
                (col("3", group("Country Code", true, country_select())))
                (col("3", group("Phone number", true, inp("phone_number", "text", "", true))))
            }))
            div class="col-sm-6" { (group("Message", slug == "sms", area("message", slug == "sms"))) }
        },
        "skype" => html! {
            div class="col-sm-4" { (group("Skype username", true, inp("skype_username", "text", "", true))) }
        },
        "location" => html! {
            div class="col-sm-4" { (group("Latitude", true, inp("latitude", "text", "40.7127753", true))) }
            div class="col-sm-4" { (group("Longitude", true, inp("longitude", "text", "-74.0059728", true))) }
        },
        "vcard" => html! {
            (row(html! {
                (col("3", group("Full name", true, inp("full_name", "text", "", true))))
                (col("3", group("Nickname", false, inp("nickname", "text", "", false))))
                (col("3", group("Email", false, inp("email", "email", "", false))))
                (col("3", group("Website", false, inp("website", "url", "https://google.it", false))))
            }))
            (row(html! {
                (col("3", group("Phone", true, inp("phone", "text", "", true))))
                (col("3", group("Home Phone", false, inp("home_phone", "text", "", false))))
                (col("3", group("Work phone", false, inp("work_phone", "text", "", false))))
                (col("3", group("Company", false, inp("company", "text", "", false))))
            }))
            (row(html! {
                (col("3", group("Role", false, inp("role", "text", "CEO, CFO, COO", false))))
                (col("3", group("Categories", false, inp("categories", "text", "A list of tags", false))))
                (col("3", group("Note", false, inp("note", "text", "", false))))
                (col("3", group("Photo", false, inp("photo", "url", "Enter the url of the photo", false))))
            }))
            (row(html! {
                (col("3", group("Address", false, inp("address", "text", "", false))))
                (col("3", group("City", false, inp("city", "text", "", false))))
                (col("3", group("Post Code", false, inp("post_code", "text", "", false))))
                (col("3", group("State", false, inp("state", "text", "", false))))
            }))
        },
        "event" => html! {
            div class="col-sm-4" { (group("Title", true, inp("title", "text", "", true))) }
            (row(html! {
                (col("4", group("Date start", true, html! {
                    div class="input-group" {
                        div class="input-group-prepend" { span class="input-group-text" { i class="far fa-clock" {} } }
                        input type="text" name="start" id="start" class="form-control float-right"
                            placeholder="YYYY-MM-DD HH:MM" required;
                    }
                })))
                (col("4", group("Date end", true, html! {
                    div class="input-group" {
                        div class="input-group-prepend" { span class="input-group-text" { i class="far fa-clock" {} } }
                        input type="text" name="end" id="end" class="form-control float-right"
                            placeholder="YYYY-MM-DD HH:MM" required;
                    }
                })))
                (col("3", group("Time zone", true, timezone_select())))
            }))
            (row(html! {
                (col("3", group("Location", false, inp("location", "text", "", false))))
                (col("5", group("Event description", false, inp("description", "text", "", false))))
                (col("3", group("URL", false, inp("url", "url", "", false))))
            }))
        },
        "bookmark" => html! {
            (row(html! {
                (col("3", group("URL", true, inp("url", "text", "", true))))
                (col("3", group("Title", false, inp("title", "text", "", false))))
            }))
        },
        "wifi" => html! {
            (row(html! {
                (col("3", group("Encryption", true, html! {
                    select name="encryption" class="form-control" {
                        option value="WPA" selected { "WPA/WPA2" }
                        option value="WEP" { "WEP" }
                        option value="" { "None" }
                    }
                })))
                (col("3", group("SSID", true, inp("ssid", "text", "", true))))
                (col("3", group("Password", false, inp("password", "text", "", false))))
            }))
        },
        "paypal" => html! {
            (row(html! {
                (col("4", group("Payment type", true, html! {
                    select name="payment_type" class="form-control" {
                        option value="_click" selected { "Buy now" }
                        option value="_cart" { "Add to cart" }
                        option value="_donations" { "Donations" }
                    }
                })))
                (col("4", group("Email", true, inp("email", "email", "", true))))
            }))
            (row(html! {
                (col("4", group("Item name", true, inp("item_name", "text", "", true))))
                (col("4", group("Item ID", false, inp("item_id", "text", "", false))))
            }))
            (row(html! {
                (col("2", group("Amount", true, html! {
                    input type="number" name="amount" step="any" min="0" class="form-control" required;
                })))
                (col("2", group("Currency", true, html! {
                    select name="currency" class="form-control" {
                        @for c in ["USD","EUR","AUD","CAD","CZK","DKK","HKD","HUF","JPY","NOK","NZD","PLN","GBP","SGD","SEK"] {
                            option value=(c) selected[c == "USD"] { (c) }
                        }
                    }
                })))
                (col("2", group("Shipping", false, html! {
                    input type="number" name="shipping" step="any" min="0" class="form-control";
                })))
                (col("2", group("Tax rate", false, html! {
                    div class="input-group" {
                        input type="text" name="tax_rate" class="form-control";
                        div class="input-group-append" { span class="input-group-text" { i class="fas fa-percent" {} } }
                    }
                })))
            }))
        },
        "bitcoin" => html! {
            (row(html! {
                (col("3", group("BTC address", true, inp("address", "text", "", true))))
                (col("3", group("Amount", true, html! {
                    div class="input-group" {
                        input type="number" name="amount" step="0.0001" min="0" class="form-control" required;
                        div class="input-group-append" { span class="input-group-text" { i class="fab fa-bitcoin" {} } }
                    }
                })))
            }))
            (row(html! {
                (col("3", group("Label", false, inp("label", "text", "Item name", false))))
                (col("3", group("Message", false, inp("message", "text", "", false))))
            }))
        },
        "2fa" => html! {
            (row(html! {
                (col("3", group("Type", true, html! {
                    select name="algorithms" class="form-control" {
                        option value="totp" selected { "Time based" }
                        option value="hotp" { "Counter based" }
                    }
                })))
                (col("3", group("Secret", true, inp("secret", "text", "", true))))
                (col("3", group("Label", true, inp("label", "text", "", true))))
                (col("3", group("Issuer", false, inp("issuer", "text", "", false))))
            }))
        },
        _ => html! {},
    }
}

/// Date-time pickers for the event form (same plugin and format as PHP).
fn event_script() -> Markup {
    html! {
        script src="/plugins/moment/moment.min.js" {}
        script {
            (PreEscaped(
                "window.addEventListener('load',function(){if(!window.jQuery||!jQuery.fn.daterangepicker)return;\
                 ['#start','#end'].forEach(function(s){jQuery(s).daterangepicker({timePicker:true,timePicker24Hour:true,\
                 singleDatePicker:true,showDropdowns:true,locale:{format:'YYYY-MM-DD HH:mm'}});});});"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::TIMEZONES;

    #[test]
    fn every_embedded_timezone_is_valid_for_the_core() {
        for (_, names) in TIMEZONES {
            for n in *names {
                let c = StaticContent::Event {
                    title: "t".into(),
                    start: "2030-01-01 10:00".into(),
                    end: "2030-01-01 11:00".into(),
                    timezone: (*n).into(),
                    location: String::new(),
                    description: String::new(),
                    url: String::new(),
                };
                assert!(c.validate().is_ok(), "{n}");
            }
        }
    }

    #[test]
    fn unknown_type_is_not_found_and_garbage_rejected() {
        assert!(matches!(
            build_content("nope", &Fields::new()),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            build_content("location", &Fields::new()),
            Err(Error::Invalid(_))
        ));
        assert!(TYPES.len() == 14);
    }
}

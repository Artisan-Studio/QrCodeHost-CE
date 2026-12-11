//! List pages (dynamic + static): search, allow-listed sort, pagination,
//! thumbnail, bulk-selection controls.

use crate::common::*;
use axum::extract::{RawQuery, State};
use maud::{html, Markup, PreEscaped};
use qr_core::{
    KindFilter, Pagination, QrKind, QrListQuery, QrSortBy, Qrcode, SortDir, StaticContent,
};
use qr_web::{
    confirm_delete_modal, delete_button, pagination_links, AppState, PageContext, WebResult,
};
use std::collections::HashMap;

const PER_PAGE: u32 = 15;

/// Parse the PHP query parameters (`search_str`, `order_by`, `order_dir`,
/// `page`) into the allow-listed query. Anything unrecognised falls back to
/// "newest first"; no free text ever reaches the repository as a column.
pub(crate) fn parse_list_query(kind: KindFilter, q: &Fields) -> QrListQuery {
    let sort_by = match q.get("order_by").map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("label") | Some("filename") => QrSortBy::Label,
        Some("created_at") => QrSortBy::CreatedAt,
        Some("updated_at") => QrSortBy::UpdatedAt,
        Some("scan") | Some("scan_count") if kind == KindFilter::Dynamic => QrSortBy::ScanCount,
        Some("id_owner") | Some("owner") => QrSortBy::Owner,
        Some("identifier") if kind == KindFilter::Dynamic => QrSortBy::Identifier,
        Some("link") if kind == KindFilter::Dynamic => QrSortBy::Target,
        Some("type") if kind == KindFilter::Static => QrSortBy::ContentType,
        _ => QrSortBy::Id,
    };
    let sort_dir = match q
        .get("order_dir")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("asc") => SortDir::Asc,
        _ => SortDir::Desc,
    };
    let search = q
        .get("search_str")
        .map(|s| s.trim().chars().take(100).collect::<String>())
        .filter(|s| !s.is_empty());
    let page = q
        .get("page")
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    QrListQuery {
        kind,
        search,
        sort_by,
        sort_dir,
        page: Pagination {
            page,
            per_page: PER_PAGE,
        },
    }
}

pub(crate) async fn dynamic_list(
    state: State<AppState>,
    page: PageContext,
    raw: RawQuery,
) -> WebResult<Markup> {
    list_page(state.0, page, raw.0, KindFilter::Dynamic).await
}

pub(crate) async fn static_list(
    state: State<AppState>,
    page: PageContext,
    raw: RawQuery,
) -> WebResult<Markup> {
    list_page(state.0, page, raw.0, KindFilter::Static).await
}

async fn list_page(
    state: AppState,
    page: PageContext,
    raw: Option<String>,
    kind: KindFilter,
) -> WebResult<Markup> {
    let q = query_map(&raw);
    let query = parse_list_query(kind, &q);
    let ctx = &page.auth.ctx;
    let result = state.qrcodes.list(ctx, &query).await?;
    let names = owner_names(&state, ctx, &page.auth.username).await?;
    // fqdns of the domains the listed codes live on (empty in CE).
    let mut domain_names: HashMap<i64, String> = HashMap::new();
    if result
        .items
        .iter()
        .any(|c| matches!(&c.kind, QrKind::Dynamic(d) if d.domain_id.is_some()))
    {
        for d in state.domains.list(ctx).await? {
            domain_names.insert(d.id.0, d.fqdn);
        }
    }
    let dynamic = kind == KindFilter::Dynamic;
    let (title, base, add, del_action) = if dynamic {
        (
            "Dynamic Qr codes",
            "/dynamic_qrcodes",
            "/dynamic_qrcode",
            "/dynamic_qrcodes/delete",
        )
    } else {
        (
            "Static Qr codes",
            "/static_qrcodes",
            "/static_qrcode",
            "/static_qrcodes/delete",
        )
    };
    let edit_base = add;

    let order_options: Vec<(&str, &str)> = if dynamic {
        vec![
            ("id", "ID"),
            ("id_owner", "Owner"),
            ("label", "Label"),
            ("identifier", "Identifier"),
            ("link", "Link"),
            ("scan", "Scans"),
            ("created_at", "Created"),
            ("updated_at", "Updated"),
        ]
    } else {
        vec![
            ("id", "ID"),
            ("id_owner", "Owner"),
            ("label", "Label"),
            ("type", "Type"),
            ("created_at", "Created"),
            ("updated_at", "Updated"),
        ]
    };
    let cur_by = match query.sort_by {
        QrSortBy::Id => "id",
        QrSortBy::Label => "label",
        QrSortBy::CreatedAt => "created_at",
        QrSortBy::UpdatedAt => "updated_at",
        QrSortBy::ScanCount => "scan",
        QrSortBy::Owner => "id_owner",
        QrSortBy::Identifier => "identifier",
        QrSortBy::Target => "link",
        QrSortBy::ContentType => "type",
    };
    let desc = query.sort_dir == SortDir::Desc;
    let search_val = query.search.clone().unwrap_or_default();

    let actions = html! {
        a href=(add) class="btn btn-success" { i class="fa fa-plus" {} " Add new" }
    };
    let content = html! {
        form action=(base) method="get" {
            div class="col-sm-12 mb-2" {
                div class="row" {
                    div class="col-5 col-md-3" {
                        div class="input-group" {
                            input type="text" class="form-control" placeholder="Search" name="search_str"
                                value=(search_val) maxlength="100";
                            div class="input-group-append" {
                                span class="input-group-text" { i class="fas fa-search" {} }
                            }
                        }
                    }
                    div class="col-5 col-md-2" {
                        select name="order_by" class="form-control" {
                            @for (v, n) in &order_options {
                                option value=(v) selected[*v == cur_by] { (n) }
                            }
                        }
                    }
                    div class="col-5 col-md-1" {
                        select name="order_dir" class="form-control" {
                            option value="Asc" selected[!desc] { "Asc" }
                            option value="Desc" selected[desc] { "Desc" }
                        }
                    }
                    div class="col-5 col-md-3" {
                        input type="submit" value="Go" class="btn btn-primary";
                    }
                }
            }
        }
        div class="row" {
            div class="col-12" id="bulk-action-div" style="display: none;" {
                form id="bulk-action" action="/qrcodes/bulk" method="post"
                    onsubmit="return this.elements.action.value!=='delete'||confirm('Delete the selected Qr codes?');" {
                    (page.csrf_input())
                    div class="col-sm-12 mb-2" {
                        div class="row" {
                            div class="col-5 col-md-3" {
                                div class="input-group" {
                                    select name="action" class="form-control" {
                                        option value="download" selected { "Download (zip)" }
                                        option value="delete" { "Delete" }
                                    }
                                    input type="hidden" name="type" value=(if dynamic { "dynamic" } else { "static" });
                                    button type="submit" class="btn btn-primary" { "Apply" }
                                }
                            }
                        }
                    }
                }
            }
            div class="col-12" {
                div class="card" {
                    div class="card-body table-responsive p-0" {
                        table class="table table-striped table-bordered" {
                            thead { tr {
                                th { input type="checkbox" id="bulk-select-all" aria-label="Select all"; }
                                th { "ID" }
                                th { "Owner" }
                                th { "Label" }
                                @if dynamic {
                                    th { "Unique redirect identifier" }
                                    th { "URL" }
                                } @else {
                                    th { "Type" }
                                    th { "Content" }
                                }
                                th { "Qr code" }
                                @if dynamic {
                                    th { "Scan" }
                                    th { "Status" }
                                }
                                th { "Operations" }
                            } }
                            tbody {
                                @for c in &result.items {
                                    (row(c, &names, &domain_names, edit_base))
                                }
                                @if result.items.is_empty() {
                                    tr { td colspan="10" class="text-center text-muted" { "No Qr codes found." } }
                                }
                            }
                        }
                    }
                    div class="card-footer clearfix" {
                        (pagination_links(result.page, result.total_pages, base, raw.as_deref()))
                    }
                }
            }
        }
        (confirm_delete_modal(
            "delete-modal", del_action, "del_id", &page.auth.csrf_token,
            if dynamic {
                "Are you sure you want to delete this row? Proceeding with the deletion it will no longer be possible to recover the unique identifier, printed codes will stop working and the created QR code will be deleted from the server."
            } else {
                "Are you sure you want to delete this row?"
            },
        ))
        (bulk_script())
    };
    Ok(page.render_with_actions(title, actions, content))
}

fn row(
    c: &Qrcode,
    names: &HashMap<i64, String>,
    domain_names: &HashMap<i64, String>,
    edit_base: &str,
) -> Markup {
    let owner = c
        .owner_user_id
        .and_then(|u| names.get(&u.0))
        .map(String::as_str)
        .unwrap_or("");
    let id = c.id.0;
    html! {
        tr {
            td { input type="checkbox" class="bulk-item" name="id" value=(id) form="bulk-action" aria-label="Select"; }
            td { (id) }
            td { (owner) }
            td { (c.label) }
            @match &c.kind {
                QrKind::Dynamic(d) => {
                    td {
                        (d.identifier.0)
                        @if let Some(fqdn) = d.domain_id.and_then(|i| domain_names.get(&i.0)) {
                            br; small class="text-muted" { (fqdn) }
                        }
                    }
                    td { (d.target.as_str()) }
                }
                QrKind::Static(s) => {
                    td { (s.content_type()) }
                    td { (preview(s)) }
                }
            }
            td { img src=(format!("/qrcodes/{id}/image")) width="100" height="100" loading="lazy" alt="QR code"; }
            @if let QrKind::Dynamic(d) = &c.kind {
                td { (d.scan_count) }
                td { (match d.state { qr_core::QrState::Enabled => "enable", qr_core::QrState::Disabled => "disable" }) }
            }
            td {
                a href=(format!("{edit_base}?edit=true&id={id}")) class="btn btn-primary" title="Edit" { i class="fas fa-edit" {} }
                " "
                (delete_button("delete-modal", &id.to_string()))
                " "
                a href=(format!("/qrcodes/{id}/image?download=1")) class="btn btn-primary" title="Download"
                    data-track="Code downloaded"
                    data-track-props=(format!(r#"{{"kind":"{}","from":"list"}}"#, match c.kind { QrKind::Dynamic(_) => "dynamic", QrKind::Static(_) => "static" })) {
                    i class="fa fa-download" {}
                }
            }
        }
    }
}

fn preview(s: &StaticContent) -> String {
    let p = s.payload();
    let mut it = p.chars();
    let head: String = it.by_ref().take(60).collect();
    if it.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Constant script: select-all + show the bulk bar while anything is ticked.
fn bulk_script() -> Markup {
    html! {
        script {
            (PreEscaped(
                "(function(){function upd(){var any=false;\
                 document.querySelectorAll('input.bulk-item').forEach(function(x){if(x.checked)any=true;});\
                 var d=document.getElementById('bulk-action-div');if(d)d.style.display=any?'block':'none';}\
                 document.addEventListener('change',function(e){var t=e.target;\
                 if(t.id==='bulk-select-all'){document.querySelectorAll('input.bulk-item').forEach(function(x){x.checked=t.checked;});upd();}\
                 else if(t.classList&&t.classList.contains('bulk-item')){upd();}});upd();})();"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(pairs: &[(&str, &str)]) -> Fields {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn sort_is_allow_listed_with_safe_fallbacks() {
        let p = parse_list_query(
            KindFilter::Dynamic,
            &q(&[("order_by", "id; DROP TABLE x"), ("order_dir", "sideways")]),
        );
        assert_eq!((p.sort_by, p.sort_dir), (QrSortBy::Id, SortDir::Desc));
        let p = parse_list_query(
            KindFilter::Dynamic,
            &q(&[("order_by", "scan"), ("order_dir", "asc"), ("page", "0")]),
        );
        assert_eq!(p.sort_by, QrSortBy::ScanCount);
        assert_eq!(p.sort_dir, SortDir::Asc);
        assert_eq!(p.page.page, 1);
        // scan sort is meaningless for static codes
        let p = parse_list_query(KindFilter::Static, &q(&[("order_by", "scan")]));
        assert_eq!(p.sort_by, QrSortBy::Id);
        let p = parse_list_query(
            KindFilter::Static,
            &q(&[("search_str", "  "), ("page", "x")]),
        );
        assert!(p.search.is_none());
        assert_eq!(p.page.page, 1);
    }
}

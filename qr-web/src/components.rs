//! Reusable AdminLTE/Bootstrap 4 components (maud).

use crate::flash::{FlashKind, FlashMessage};
use maud::{html, Markup};

/// `<input type="hidden" name="csrf_token" value="...">` for every
/// non-GET form in the authenticated app.
pub fn csrf_input(token: &str) -> Markup {
    html! { input type="hidden" name="csrf_token" value=(token); }
}

/// Port of the PHP `flash_messages.php` alerts.
pub fn flash_alerts(msgs: &[FlashMessage]) -> Markup {
    html! {
        @for m in msgs {
            @let (class, label) = match m.kind {
                FlashKind::Success => ("alert-success", "Success! "),
                FlashKind::Failure => ("alert-danger", "Oops! "),
                FlashKind::Info => ("alert-info", ""),
            };
            section class="content" {
                div class="container-fluid" {
                    div class="row" {
                        div class="col-12" {
                            div class="card-body p-0" {
                                div class={"alert " (class) " alert-dismissible"} role="alert" {
                                    button type="button" class="close" data-dismiss="alert" aria-hidden="true" { "×" }
                                    @match m.kind {
                                        FlashKind::Success => { i class="icon fas fa-check" {} " " }
                                        FlashKind::Failure => { i class="fas fa-times" {} " " }
                                        FlashKind::Info => { i class="fas fa-info-circle" {} " " }
                                    }
                                    @if !label.is_empty() { strong { (label) } }
                                    (m.text)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Port of PHP `paginationLinks`: First, a window of up to 4 pages either
/// side of `current`, an ellipsis when the window stops short, Last.
///
/// `base_url` is the page's own path (developer-supplied, e.g.
/// `/qrcodes/dynamic`); `query` is the request's raw query string, whose
/// parameters are preserved (re-encoded) except `page`. Renders nothing
/// when there is a single page. Everything is HTML-escaped by maud.
pub fn pagination_links(
    current: u32,
    total_pages: u32,
    base_url: &str,
    query: Option<&str>,
) -> Markup {
    if total_pages <= 1 {
        return html! {};
    }
    let current = current.clamp(1, total_pages);
    let mut kept = form_urlencoded::Serializer::new(String::new());
    for (k, v) in form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
        if k != "page" {
            kept.append_pair(&k, &v);
        }
    }
    let kept = kept.finish();
    let href = |page: u32| -> String {
        if kept.is_empty() {
            format!("{base_url}?page={page}")
        } else {
            format!("{base_url}?{kept}&page={page}")
        }
    };
    let start = if current > 5 { current - 4 } else { 1 };
    let end = (current + 4).min(total_pages);
    html! {
        ul class="pagination pagination-sm m-0 float-right" {
            @if current == 1 {
                li class="page-item disabled" { a class="page-link" { "First" } }
            } @else {
                li class="page-item" { a class="page-link" href=(href(1)) { "First" } }
            }
            @for i in start..=end {
                li class={"page-item" @if i == current { " active" }} {
                    a class="page-link" href=(href(i)) { (i) }
                }
                @if i == current + 4 && i < total_pages {
                    li class="page-item disabled" { a class="page-link" { "..." } }
                }
            }
            @if current == total_pages {
                li class="page-item disabled" { a class="page-link" { "Last" } }
            } @else {
                li class="page-item" { a class="page-link" href=(href(total_pages)) { "Last" } }
            }
        }
    }
}

/// The red trash button that opens the modal from `confirm_delete_modal`.
/// `value` (e.g. the row id) is copied into the modal's hidden field.
pub fn delete_button(modal_id: &str, value: &str) -> Markup {
    html! {
        a class="btn btn-danger delete_btn" role="button" data-toggle="modal"
            data-target={"#" (modal_id)} data-del_id=(value) {
            i class="fas fa-trash" {}
        }
    }
}

/// Bootstrap confirm modal (port of the PHP delete modal). Submits a POST
/// to `action` with hidden fields `{field}` (set from the clicked
/// `delete_button`) and `csrf_token`. `field` is typically `"del_id"`
/// like the PHP app.
pub fn confirm_delete_modal(
    modal_id: &str,
    action: &str,
    field: &str,
    csrf_token: &str,
    message: &str,
) -> Markup {
    // The script is vanilla (jQuery is loaded at the end of <body>) and
    // delegated, so it also works for HTMX-swapped rows.
    let script = format!(
        "document.addEventListener('click',function(e){{var b=e.target.closest('.delete_btn');\
         if(!b)return;var m=document.getElementById({id});if(!m)return;\
         var i=m.querySelector('input[name=\"'+{field}+'\"]');if(i)i.value=b.getAttribute('data-del_id');}});",
        id = serde_json::to_string(modal_id).unwrap_or_default(),
        field = serde_json::to_string(field).unwrap_or_default(),
    );
    html! {
        div class="modal fade" id=(modal_id) role="dialog" {
            div class="modal-dialog" {
                form action=(action) method="post" {
                    (csrf_input(csrf_token))
                    div class="modal-content" {
                        div class="modal-header" {
                            h4 class="modal-title" { "Confirm" }
                            button type="button" class="close" data-dismiss="modal" aria-label="Close" {
                                span aria-hidden="true" { "×" }
                            }
                        }
                        div class="modal-body" {
                            input type="hidden" name=(field) value="";
                            p { (message) }
                        }
                        div class="modal-footer" {
                            button type="submit" class="btn btn-danger" { "Delete" }
                            button type="button" class="btn btn-default" data-dismiss="modal" { "Close" }
                        }
                    }
                }
            }
        }
        script { (maud::PreEscaped(script)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(m: Markup) -> String {
        m.into_string()
    }

    #[test]
    fn single_page_renders_nothing() {
        assert_eq!(s(pagination_links(1, 1, "/x", None)), "");
        assert_eq!(s(pagination_links(1, 0, "/x", None)), "");
    }

    #[test]
    fn first_page_of_three() {
        let h = s(pagination_links(1, 3, "/x", None));
        assert!(h.contains(r#"<li class="page-item disabled"><a class="page-link">First</a></li>"#));
        assert!(h.contains(
            r#"<li class="page-item active"><a class="page-link" href="/x?page=1">1</a></li>"#
        ));
        assert!(h.contains(r#"href="/x?page=3">Last"#));
        assert!(!h.contains("..."));
    }

    #[test]
    fn window_and_ellipsis() {
        let h = s(pagination_links(7, 20, "/x", None));
        // window 3..=11 then ellipsis then Last
        assert!(h.contains(">3</a>") && h.contains(">11</a>"));
        assert!(!h.contains(">2</a>") && !h.contains(">12</a>"));
        assert!(h.contains("...") && h.contains(">Last</a>"));
        assert!(h.contains(r#"class="page-item active"><a class="page-link" href="/x?page=7""#));
    }

    #[test]
    fn query_preserved_page_replaced_and_escaped() {
        let h = s(pagination_links(
            2,
            3,
            "/x",
            Some("search=a%26b&page=9&sort=<id>"),
        ));
        assert!(
            h.contains("search=a%26b&amp;sort=%3Cid%3E&amp;page=3"),
            "{h}"
        );
        assert!(!h.contains("page=9"));
        assert!(!h.contains("<id>"));
    }

    #[test]
    fn last_page_disables_last() {
        let h = s(pagination_links(3, 3, "/x", None));
        assert!(h.contains(r#"<li class="page-item disabled"><a class="page-link">Last</a></li>"#));
    }

    #[test]
    fn flash_text_is_escaped() {
        let h = s(flash_alerts(&[FlashMessage::failure("<img src=x>")]));
        assert!(h.contains("alert-danger") && h.contains("&lt;img"));
        assert!(!h.contains("<img"));
    }

    #[test]
    fn csrf_input_escapes() {
        assert_eq!(
            s(csrf_input("a\"b")),
            r#"<input type="hidden" name="csrf_token" value="a&quot;b">"#
        );
    }
}

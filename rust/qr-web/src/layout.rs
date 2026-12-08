//! The AdminLTE 3 shell in maud. Asset URLs are the same absolute
//! `/plugins/...` and `/dist/...` paths the PHP app used (made absolute so
//! they work from any route depth), so a copy of the PHP app's `plugins/`
//! and `dist/` directories placed in `Config::asset_dir` works unchanged.

use crate::components::{csrf_input, flash_alerts};
use crate::config::Config;
use crate::flash::FlashMessage;
use crate::module::{role_satisfies, NavEntry};
use crate::session::AuthContext;
use crate::state::AppState;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use maud::{html, Markup, DOCTYPE};
use std::sync::Arc;

/// Sorted nav list of all modules, shared via a request extension by the
/// composer.
#[derive(Debug, Clone, Default)]
pub struct SharedNav(pub Arc<Vec<NavEntry>>);

/// Everything `page()` needs, as one extractor for authenticated handlers:
///
/// ```ignore
/// async fn list(page: PageContext) -> Markup {
///     page.render("Dynamic Qr codes", html! { /* content */ })
/// }
/// ```
#[derive(Debug, Clone)]
pub struct PageContext {
    pub auth: AuthContext,
    pub nav: Arc<Vec<NavEntry>>,
    pub flashes: Vec<FlashMessage>,
    pub config: Arc<Config>,
    /// Request path, used to highlight the active sidebar entry.
    pub path: String,
}

impl PageContext {
    pub fn csrf_input(&self) -> Markup {
        csrf_input(&self.auth.csrf_token)
    }
    /// Full page with a plain title header.
    pub fn render(&self, title: &str, content: Markup) -> Markup {
        page(self, title, content)
    }
    /// Full page whose header row carries `actions` (right-aligned, e.g.
    /// an "Add new" button).
    pub fn render_with_actions(&self, title: &str, actions: Markup, content: Markup) -> Markup {
        page_with_actions(self, title, actions, content)
    }
}

#[axum::async_trait]
impl FromRequestParts<AppState> for PageContext {
    type Rejection = crate::error::WebError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth = AuthContext::from_request_parts(parts, state).await?;
        let nav = parts
            .extensions
            .get::<SharedNav>()
            .map(|n| n.0.clone())
            .unwrap_or_default();
        let flashes = crate::flash::parse_flash(&parts.headers);
        Ok(PageContext {
            auth,
            nav,
            flashes,
            config: state.config.clone(),
            path: parts.uri.path().to_owned(),
        })
    }
}

fn head(config: &Config, title: &str) -> Markup {
    html! {
        meta charset="utf-8";
        meta name="viewport" content="width=device-width, initial-scale=1";
        meta http-equiv="x-ua-compatible" content="ie=edge";
        title { (title) " - " (config.app_name) }
        link rel="stylesheet" href="/plugins/fontawesome-free/css/all.min.css";
        link rel="stylesheet" href="/dist/css/adminlte.min.css";
        link rel="stylesheet" href="/plugins/bootstrap-colorpicker/css/bootstrap-colorpicker.min.css";
        link rel="stylesheet" href="/plugins/daterangepicker/daterangepicker.css";
        link rel="stylesheet" type="text/css" href="/plugins/overlayScrollbars/css/OverlayScrollbars.css";
        link rel="stylesheet" href="https://fonts.googleapis.com/css?family=Source+Sans+Pro:300,400,400i,700";
        link rel="stylesheet" href="/dist/css/custom.css";
    }
}

fn scripts(config: &Config) -> Markup {
    html! {
        script src="/plugins/jquery/jquery.min.js" {}
        script src="/plugins/bootstrap/js/bootstrap.bundle.min.js" {}
        script src="/dist/js/adminlte.js" {}
        script src="/dist/js/custom.js" {}
        script src="/plugins/bootstrap-colorpicker/js/bootstrap-colorpicker.min.js" {}
        script src="/plugins/daterangepicker/daterangepicker.js" {}
        script src="/plugins/overlayScrollbars/js/OverlayScrollbars.js" {}
        script src=(config.htmx_src) defer {}
    }
}

fn icon_class(icon: &str) -> String {
    if icon.contains(' ') {
        icon.to_owned()
    } else {
        format!("fas {icon}")
    }
}

fn is_active(path: &str, href: &str) -> bool {
    if href == "/" {
        return path == "/";
    }
    path == href
        || path
            .strip_prefix(href)
            .map(|r| r.starts_with('/'))
            .unwrap_or(false)
}

enum SidebarItem<'a> {
    Single(&'a NavEntry),
    Group {
        label: &'a str,
        icon: &'a str,
        entries: Vec<&'a NavEntry>,
    },
}

/// Role-filtered nav entries, with grouped ones gathered under a single
/// tree node placed where the group's first entry sorts.
fn sidebar_items<'a>(ctx: &'a PageContext) -> Vec<SidebarItem<'a>> {
    let mut out: Vec<SidebarItem<'a>> = Vec::new();
    for e in ctx.nav.iter().filter(|e| {
        e.required_role
            .map(|r| role_satisfies(ctx.auth.ctx.role, r))
            .unwrap_or(true)
    }) {
        match &e.group {
            None => out.push(SidebarItem::Single(e)),
            Some((label, icon)) => {
                let existing = out.iter_mut().find_map(|i| match i {
                    SidebarItem::Group {
                        label: l, entries, ..
                    } if *l == label.as_str() => Some(entries),
                    _ => None,
                });
                match existing {
                    Some(entries) => entries.push(e),
                    None => out.push(SidebarItem::Group {
                        label,
                        icon,
                        entries: vec![e],
                    }),
                }
            }
        }
    }
    out
}

fn nav_link(ctx: &PageContext, e: &NavEntry) -> Markup {
    html! {
        li class="nav-item" {
            a href=(e.href) class={"nav-link" @if is_active(&ctx.path, &e.href) { " active" }} {
                i class={"nav-icon " (icon_class(e.icon.as_deref().unwrap_or("far fa-circle")))} {}
                p { (e.label) }
            }
        }
    }
}

fn sidebar(ctx: &PageContext) -> Markup {
    html! {
        aside class="main-sidebar sidebar-dark-primary elevation-4" {
            a href="/" class="brand-link" {
                img src="/dist/img/Symbol_WhiteBlue.png" alt="Logo" class="brand-image" style="opacity: .8";
                span class="brand-text font-weight-light" { (ctx.config.app_name) }
            }
            div class="sidebar" {
                nav class="mt-2" {
                    ul class="nav nav-pills nav-sidebar flex-column nav-legacy" data-widget="treeview" role="menu" data-accordion="false" {
                        @for item in sidebar_items(ctx) {
                            @match item {
                                SidebarItem::Single(e) => { (nav_link(ctx, e)) }
                                SidebarItem::Group { label, icon, entries } => {
                                    @let open = entries.iter().any(|e| is_active(&ctx.path, &e.href));
                                    li class={"nav-item has-treeview" @if open { " menu-open" }} {
                                        a href="#" class={"nav-link" @if open { " active" }} {
                                            i class={"nav-icon " (icon_class(icon))} {}
                                            p { (label) i class="right fas fa-angle-left" {} }
                                        }
                                        ul class="nav nav-treeview" {
                                            @for e in entries { (nav_link(ctx, e)) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn navbar(ctx: &PageContext) -> Markup {
    html! {
        nav class="main-header navbar navbar-expand navbar-white navbar-light" {
            ul class="navbar-nav" {
                li class="nav-item" {
                    a class="nav-link" data-widget="pushmenu" href="#" role="button" { i class="fas fa-bars" {} }
                }
            }
            ul class="navbar-nav ml-auto" {
                li class="nav-item dropdown" {
                    a class="nav-link" data-toggle="dropdown" href="#" {
                        i class="fas fa-user" {} " " (ctx.auth.username)
                    }
                    div class="dropdown-menu dropdown-menu-lg dropdown-menu-right" {
                        div class="dropdown-divider" {}
                        form method="post" action="/logout" class="m-0" {
                            (ctx.csrf_input())
                            button type="submit" class="dropdown-item" {
                                i class="fas fa-sign-out-alt" {} " Logout"
                            }
                        }
                    }
                }
            }
        }
    }
}

fn footer(config: &Config) -> Markup {
    html! {
        footer class="main-footer text-sm" {
            strong { (config.app_name) }
            div class="float-right d-none d-sm-inline-block" {
                b { "Version" } " " (env!("CARGO_PKG_VERSION"))
            }
        }
    }
}

/// Full authenticated page: head, navbar (with CSRF logout form), sidebar
/// from the live module nav (filtered by the actor's role), flash alerts,
/// content, footer, scripts. The `<body>` carries
/// `hx-headers='{"X-CSRF-Token": ...}'` so every HTMX request is CSRF-valid.
pub fn page(ctx: &PageContext, title: &str, content: Markup) -> Markup {
    page_with_actions(ctx, title, html! {}, content)
}

pub fn page_with_actions(
    ctx: &PageContext,
    title: &str,
    actions: Markup,
    content: Markup,
) -> Markup {
    let hx = serde_json::json!({ "X-CSRF-Token": ctx.auth.csrf_token }).to_string();
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                (head(&ctx.config, title))
                meta name="csrf-token" content=(ctx.auth.csrf_token);
            }
            body class="hold-transition sidebar-mini layout-fixed layout-navbar-fixed layout-footer-fixed" hx-headers=(hx) {
                div class="wrapper" {
                    (navbar(ctx))
                    (sidebar(ctx))
                    div class="content-wrapper" {
                        div class="content-header" {
                            div class="container-fluid" {
                                div class="row mb-2" {
                                    div class="col-sm-6" { h1 class="m-0 text-dark" { (title) } }
                                    div class="col-sm-6" {
                                        ol class="breadcrumb float-sm-right" {
                                            li class="breadcrumb-item" { (actions) }
                                        }
                                    }
                                }
                            }
                        }
                        (flash_alerts(&ctx.flashes))
                        section class="content" {
                            div class="container-fluid" { (content) }
                        }
                    }
                    aside class="control-sidebar control-sidebar-dark" {}
                    (footer(&ctx.config))
                }
                (scripts(&ctx.config))
            }
        }
    }
}

/// Chrome-less page for unauthenticated screens (login). `body_class` is
/// e.g. `"login-page"`.
pub fn bare_page(config: &Config, title: &str, body_class: &str, content: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head { (head(config, title)) }
            body class=(body_class) style="min-height: 512.391px;" {
                (content)
                script src="/plugins/jquery/jquery.min.js" {}
                script src="/plugins/bootstrap/js/bootstrap.bundle.min.js" {}
                script src="/dist/js/adminlte.js" {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_matching() {
        assert!(is_active("/", "/"));
        assert!(!is_active("/qrcodes", "/"));
        assert!(is_active("/qrcodes/dynamic", "/qrcodes"));
        assert!(!is_active("/qrcodesX", "/qrcodes"));
    }

    #[test]
    fn icon_prefixing() {
        assert_eq!(icon_class("fa-qrcode"), "fas fa-qrcode");
        assert_eq!(icon_class("far fa-circle"), "far fa-circle");
    }
}

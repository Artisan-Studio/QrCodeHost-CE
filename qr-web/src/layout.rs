//! The AdminLTE 3 shell in maud. Asset URLs are the same absolute
//! `/plugins/...` and `/dist/...` paths the PHP app used (made absolute so
//! they work from any route depth), so a copy of the PHP app's `plugins/`
//! and `dist/` directories placed in `Config::asset_dir` works unchanged.

use crate::components::{csrf_input, flash_alerts};
use crate::config::{Config, Layout};
use crate::flash::FlashMessage;
use crate::module::{role_satisfies, NavEntry};
use crate::session::AuthContext;
use crate::state::AppState;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use maud::{html, Markup, PreEscaped, DOCTYPE};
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

/// Plausible's queue stub and `init()`, as Plausible's install snippet has
/// them. Calls made before the async script loads are queued.
const PLAUSIBLE_INIT: &str =
    "window.plausible=window.plausible||function(){(plausible.q=plausible.q||[]).push(arguments)},\
plausible.init=plausible.init||function(i){plausible.o=i||{}};plausible.init();";

/// Custom events from markup, so views never write JavaScript for tracking:
///
/// * `data-track="Name"` on a `<form>` sends on submit (after the browser's
///   own validation passed); on an `<a>` or `<button>`, on click.
/// * `data-track-event="Name"` on any element sends once when it appears:
///   on page load, or when htmx swaps it in. For outcomes only the server
///   knows (a code was generated, a checkout completed).
/// * `data-track-props='{"k":"v"}'` adds custom properties to either.
///
/// Never put personal data (names, emails, hostnames) in props.
pub const TRACK_JS: &str = "(function(){\
function props(el){try{return JSON.parse(el.getAttribute('data-track-props')||'{}')}catch(e){return {}}}\
function send(n,p){if(n&&window.plausible){window.plausible(n,{props:p})}}\
function fire(root){if(!root||!root.querySelectorAll)return;\
var els=Array.prototype.slice.call(root.querySelectorAll('[data-track-event]'));\
if(root.matches&&root.matches('[data-track-event]'))els.unshift(root);\
els.forEach(function(el){var n=el.getAttribute('data-track-event');el.removeAttribute('data-track-event');send(n,props(el))})}\
document.addEventListener('DOMContentLoaded',function(){fire(document)});\
document.addEventListener('htmx:afterSettle',function(e){fire(e.target)});\
document.addEventListener('submit',function(e){var f=e.target;\
if(f&&f.hasAttribute&&f.hasAttribute('data-track'))send(f.getAttribute('data-track'),props(f))},true);\
document.addEventListener('click',function(e){var a=e.target&&e.target.closest&&e.target.closest('a[data-track],button[data-track]');\
if(a)send(a.getAttribute('data-track'),props(a))},true);\
})();";

/// The analytics tags for `<head>`: Plausible's script, its init, and
/// [`TRACK_JS`]. Empty unless `PLAUSIBLE_SCRIPT_SRC` is set. Every page
/// built by this crate includes it; editions with their own page shells
/// call it in their `<head>`.
pub fn analytics(config: &Config) -> Markup {
    let Some(src) = config.analytics_script_src.as_deref() else {
        return html! {};
    };
    html! {
        script async src=(src) {}
        script { (PreEscaped(PLAUSIBLE_INIT)) }
        script { (PreEscaped(TRACK_JS)) }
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
        (analytics(config))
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

fn visible(ctx: &PageContext, e: &NavEntry) -> bool {
    e.required_role
        .map(|r| role_satisfies(ctx.auth.ctx.role, r))
        .unwrap_or(true)
}

/// Role-filtered nav entries, with grouped ones gathered under a single
/// tree node (sidebar) or dropdown (top bar) placed where the group's first
/// entry sorts. `bar_only` leaves out the entries meant for the top bar's
/// user menu.
fn nav_items<'a>(ctx: &'a PageContext, bar_only: bool) -> Vec<SidebarItem<'a>> {
    let mut out: Vec<SidebarItem<'a>> = Vec::new();
    for e in ctx
        .nav
        .iter()
        .filter(|e| visible(ctx, e) && !(bar_only && e.user_menu))
    {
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
                p { (e.label) (badge(e, "right")) }
            }
        }
    }
}

/// The small pill next to a label, if the entry has one.
fn badge(e: &NavEntry, extra: &str) -> Markup {
    html! {
        @if let Some(b) = &e.badge {
            span class={"badge badge-info nav-badge " (extra)} { (b) }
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
                        @for item in nav_items(ctx, false) {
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

fn bar_link(ctx: &PageContext, e: &NavEntry) -> Markup {
    let active = is_active(&ctx.path, &e.href);
    html! {
        li class="nav-item" {
            a href=(e.href) class={"nav-link" @if active { " active" }} aria-current=[active.then_some("page")] {
                @if let Some(i) = &e.icon { i class={(icon_class(i)) " mr-1"} {} }
                (e.label) (badge(e, "ml-2"))
            }
        }
    }
}

fn user_menu(ctx: &PageContext) -> Markup {
    let entries: Vec<&NavEntry> = ctx
        .nav
        .iter()
        .filter(|e| e.user_menu && visible(ctx, e))
        .collect();
    let any_active = entries.iter().any(|e| is_active(&ctx.path, &e.href));
    html! {
        li class="nav-item dropdown user-menu" {
            a class={"nav-link dropdown-toggle" @if any_active { " active" }} href="#" data-toggle="dropdown"
                aria-haspopup="true" aria-expanded="false" {
                i class="fas fa-user-circle mr-1" {} span class="user-name d-none d-md-inline-block" { (ctx.auth.username) }
            }
            div class="dropdown-menu dropdown-menu-right" {
                span class="dropdown-header" { "Signed in as " strong { (ctx.auth.username) } }
                @if !entries.is_empty() {
                    div class="dropdown-divider" {}
                    @for e in entries {
                        @let active = is_active(&ctx.path, &e.href);
                        a href=(e.href) class={"dropdown-item" @if active { " active" }} {
                            @if let Some(i) = &e.icon { i class={(icon_class(i)) " mr-2"} {} }
                            (e.label) (badge(e, "ml-2"))
                        }
                    }
                }
                div class="dropdown-divider" {}
                form method="post" action="/logout" class="m-0" {
                    (ctx.csrf_input())
                    button type="submit" class="dropdown-item" {
                        i class="fas fa-sign-out-alt mr-2" {} "Logout"
                    }
                }
            }
        }
    }
}

/// The top-bar shell's navbar: brand, nav links and dropdowns (collapsing
/// behind a hamburger on small screens), user menu on the right.
fn topnav(ctx: &PageContext) -> Markup {
    html! {
        nav class="main-header navbar navbar-expand-md navbar-dark topnav" {
            div class="container" {
                a href="/" class="navbar-brand" {
                    i class="fas fa-qrcode text-primary mr-2" {}
                    span class="brand-text font-weight-light" { (ctx.config.app_name) }
                }
                button class="navbar-toggler order-2" type="button" data-toggle="collapse"
                    data-target="#topnav-collapse" aria-controls="topnav-collapse"
                    aria-expanded="false" aria-label="Toggle navigation" {
                    span class="navbar-toggler-icon" {}
                }
                div class="collapse navbar-collapse order-3" id="topnav-collapse" {
                    ul class="navbar-nav" {
                        @for item in nav_items(ctx, true) {
                            @match item {
                                SidebarItem::Single(e) => { (bar_link(ctx, e)) }
                                SidebarItem::Group { label, icon, entries } => {
                                    @let open = entries.iter().any(|e| is_active(&ctx.path, &e.href));
                                    li class="nav-item dropdown" {
                                        a href="#" class={"nav-link dropdown-toggle" @if open { " active" }}
                                            data-toggle="dropdown" aria-haspopup="true" aria-expanded="false" {
                                            i class={(icon_class(icon)) " mr-1"} {} (label)
                                        }
                                        div class="dropdown-menu" {
                                            @for e in entries {
                                                @let active = is_active(&ctx.path, &e.href);
                                                a href=(e.href) class={"dropdown-item" @if active { " active" }} {
                                                    (e.label) (badge(e, "ml-2"))
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                ul class="navbar-nav ml-auto order-1 order-md-4 navbar-no-expand" { (user_menu(ctx)) }
            }
        }
    }
}

fn footer(config: &Config) -> Markup {
    let inner = html! {
        strong { (config.app_name) }
        div class="float-right d-none d-sm-inline-block" {
            b { "Version" } " " (env!("CARGO_PKG_VERSION"))
        }
    };
    html! {
        footer class="main-footer text-sm" {
            @if config.layout == Layout::TopNav {
                div class="container" { (inner) }
            } @else {
                (inner)
            }
        }
    }
}

fn body_class(config: &Config) -> &'static str {
    match config.layout {
        Layout::Sidebar => {
            "hold-transition sidebar-mini layout-fixed layout-navbar-fixed layout-footer-fixed"
        }
        Layout::TopNav => "hold-transition layout-top-nav",
    }
}

/// Full authenticated page: head, navbar (with CSRF logout form), sidebar
/// from the live module nav (filtered by the actor's role), flash alerts,
/// content, footer, scripts. With `Layout::TopNav` the navbar is the dark
/// top bar and there is no sidebar. The `<body>` carries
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
    let top = ctx.config.layout == Layout::TopNav;
    let container = if top { "container" } else { "container-fluid" };
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                (head(&ctx.config, title))
                meta name="csrf-token" content=(ctx.auth.csrf_token);
            }
            body class=(body_class(&ctx.config)) hx-headers=(hx) {
                div class="wrapper" {
                    @if top {
                        (topnav(ctx))
                    } @else {
                        (navbar(ctx))
                        (sidebar(ctx))
                    }
                    div class="content-wrapper" {
                        div class="content-header" {
                            div class=(container) {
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
                            div class=(container) { (content) }
                        }
                    }
                    @if !top { aside class="control-sidebar control-sidebar-dark" {} }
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
    use chrono::Utc;
    use qr_core::{Role, Session, TenantContext, TenantId, UserId};

    fn entries() -> Vec<NavEntry> {
        vec![
            NavEntry::new("Dashboard", "/").icon("fa-home").order(0),
            NavEntry::new("List all", "/dynamic").group("Dynamic codes", "fa-qrcode"),
            NavEntry::new("Add new", "/dynamic/new").group("Dynamic codes", "fa-qrcode"),
            NavEntry::new("Domains", "/domains").badge("Pro"),
            NavEntry::new("Users", "/users").required_role(Role::Super),
            NavEntry::new("Billing", "/billing").in_user_menu(),
        ]
    }

    fn ctx(layout: Layout, role: Role, path: &str) -> PageContext {
        let now = Utc::now();
        PageContext {
            auth: AuthContext {
                ctx: TenantContext {
                    tenant_id: TenantId(1),
                    actor: UserId(1),
                    role,
                },
                session: Session {
                    id_hash: "h".into(),
                    user_id: UserId(1),
                    tenant_id: TenantId(1),
                    csrf_token: "tok".into(),
                    created_at: now,
                    last_seen_at: now,
                    expires_at: now,
                },
                csrf_token: "tok".into(),
                username: "alice".into(),
            },
            nav: Arc::new(entries()),
            flashes: vec![FlashMessage::success("Saved it")],
            config: Arc::new(Config {
                layout,
                ..Config::default()
            }),
            path: path.into(),
        }
    }

    fn render(layout: Layout, role: Role, path: &str) -> String {
        let c = ctx(layout, role, path);
        c.render_with_actions("Things", html! { "ACTION" }, html! { p { "BODY" } })
            .into_string()
    }

    #[test]
    fn analytics_tags_only_when_configured() {
        let h = render(Layout::default(), Role::Admin, "/");
        assert!(!h.contains("plausible"), "{h}");
        let on = Config {
            analytics_script_src: Some("https://stats.example.net/js/pa-1.js".into()),
            ..Config::default()
        };
        let h = analytics(&on).into_string();
        assert!(h.contains(r#"<script async src="https://stats.example.net/js/pa-1.js"></script>"#));
        assert!(h.contains("plausible.init()"));
        assert!(h.contains("data-track-event"));
        // The bare (login) page carries it too.
        let b = bare_page(&on, "Login", "login-page", html! {}).into_string();
        assert!(b.contains("pa-1.js"));
    }

    #[test]
    fn default_layout_is_the_sidebar() {
        assert_eq!(Config::default().layout, Layout::Sidebar);
        let h = render(Layout::default(), Role::Super, "/");
        assert!(h.contains("main-sidebar"));
        assert!(h.contains("sidebar-mini"));
        assert!(!h.contains("layout-top-nav"));
        assert!(!h.contains("navbar-toggler"));
        // The badge shows in the sidebar too; the user-menu entry is a plain item.
        assert!(h.contains(r#"badge badge-info nav-badge right">Pro"#));
        assert!(h.contains(r#"href="/billing""#));
    }

    #[test]
    fn topnav_renders_links_groups_and_badge() {
        let h = render(Layout::TopNav, Role::Super, "/domains");
        assert!(h.contains(r#"<body class="hold-transition layout-top-nav""#));
        assert!(!h.contains("main-sidebar"));
        assert!(!h.contains("sidebar-mini"));
        assert!(h.contains("navbar-toggler"));
        assert!(h.contains(r#"id="topnav-collapse""#));
        // Top-level entries are links, grouped ones one dropdown.
        assert!(h.contains(r#"href="/domains""#));
        assert!(h.contains(r#"badge badge-info nav-badge ml-2">Pro"#));
        assert_eq!(h.matches("Dynamic codes").count(), 1);
        assert!(
            h.contains(r#"class="dropdown-item" href="/dynamic""#)
                || h.contains(r#"href="/dynamic" class="dropdown-item""#)
        );
        assert!(h.contains(r#"href="/dynamic/new""#));
        // Content area, header, actions and flashes survive.
        assert!(h.contains("<h1"));
        assert!(h.contains("ACTION") && h.contains("BODY"));
        assert!(h.contains("Saved it"));
        assert!(h.contains(r#"hx-headers="#));
        assert!(h.contains("main-footer"));
    }

    #[test]
    fn topnav_marks_the_active_entry() {
        let h = render(Layout::TopNav, Role::Super, "/domains");
        assert!(h.contains(r#"class="nav-link active" aria-current="page""#));
        assert_eq!(h.matches(r#"nav-link active"#).count(), 1);
        // A child of a group lights the dropdown toggle, not the plain links.
        let h = render(Layout::TopNav, Role::Super, "/dynamic/new");
        assert!(h.contains(r#"nav-link dropdown-toggle active"#));
        assert!(
            h.contains(r#"dropdown-item active" href="/dynamic/new""#)
                || h.contains(r#"href="/dynamic/new" class="dropdown-item active""#)
        );
        assert!(!h.contains(r#"nav-link active"#));
    }

    #[test]
    fn topnav_filters_by_role() {
        let member = render(Layout::TopNav, Role::Member, "/");
        assert!(!member.contains(r#"href="/users""#));
        let sup = render(Layout::TopNav, Role::Super, "/");
        assert!(sup.contains(r#"href="/users""#));
        let side = render(Layout::Sidebar, Role::Member, "/");
        assert!(!side.contains(r#"href="/users""#));
    }

    #[test]
    fn topnav_user_menu_has_entries_and_logout() {
        let h = render(Layout::TopNav, Role::Member, "/");
        let at = h.find("user-menu").expect("user menu");
        let menu = &h[at..];
        assert!(menu.contains("alice"));
        assert!(menu.contains(r#"href="/billing""#));
        assert!(menu.contains(r#"action="/logout""#));
        assert!(menu.contains(r#"name="csrf_token""#) || menu.contains("tok"));
        // The user-menu entry is not repeated in the bar itself.
        assert_eq!(h.matches(r#"href="/billing""#).count(), 1);
        assert!(h[..at].find(r#"href="/billing""#).is_none());
    }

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

//! # qr-web
//!
//! The axum application shell shared by CE and hosted binaries.
//!
//! ## Writing a module
//! ```ignore
//! use qr_web::*;
//!
//! pub struct HelloModule;
//! impl Module for HelloModule {
//!     fn name(&self) -> &'static str { "hello" }
//!     fn routes(&self) -> axum::Router<AppState> {
//!         axum::Router::new().route("/hello", axum::routing::get(hello))
//!     }
//!     fn nav(&self) -> Vec<NavEntry> {
//!         vec![NavEntry::new("Hello", "/hello").icon("fa-hand-peace").order(50)]
//!     }
//! }
//! // PageContext = AuthContext + nav + flashes + config. Only reachable
//! // when logged in; a POST route automatically requires the CSRF token.
//! async fn hello(page: PageContext) -> maud::Markup {
//!     page.render("Hello", maud::html! { p { "Hi " (page.auth.username) } })
//! }
//! ```
//! Mutating handlers: put `(page.csrf_input())` in the `<form>`; HTMX
//! requests get the `X-CSRF-Token` header automatically from `<body hx-headers>`.
//! Return `WebResult<T>` and use `?` on any `qr_core::Result`.
//! Redirect with a message: `redirect_with_flash("/x", FlashMessage::success("Saved"))`.
//!
//! ## Assets
//! The shell references `/plugins/...` and `/dist/...` (same relative
//! paths the PHP app used, made absolute). They are served from
//! `Config::asset_dir` (`ASSET_DIR`, default `./assets`) which must contain
//! a copy of the PHP app's `plugins/` and `dist/` directories; htmx is
//! expected at `Config::htmx_src` (default `/dist/js/htmx.min.js`). The
//! plugin trees are deliberately NOT vendored in this crate; the CE
//! binary/Docker image ships them in `assets/`.

pub mod components;
pub mod compose;
pub mod config;
pub mod cookies;
pub mod csrf;
pub mod error;
pub mod flash;
pub mod layout;
pub mod module;
pub mod password;
pub mod proxy;
pub mod session;
pub mod state;
pub mod token;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use components::{
    confirm_delete_modal, csrf_input, delete_button, flash_alerts, pagination_links,
};
pub use compose::build;
pub use config::Config;
pub use error::{WebError, WebResult};
pub use flash::{redirect_with_flash, FlashKind, FlashMessage, Flashes};
pub use layout::{bare_page, page, page_with_actions, PageContext};
pub use module::{
    role_satisfies, Backend, Migration, MigrationError, MigrationRunner, Migrations, Module,
    NavEntry, PlannedMigration,
};
pub use password::{dummy_hash, hash_password, verify_password, Verification};
pub use session::{
    auth_middleware, authenticate, end_session, start_session, AuthContext, AuthOutcome,
};
pub use state::AppState;
pub use token::{ct_eq, hash_token, random_token};

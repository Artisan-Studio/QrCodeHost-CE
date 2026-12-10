//! # qr-web
//!
//! The axum application shell shared by CE and hosted binaries.
//!
//! ## Writing a module
//! See `docs/architecture/writing-a-module.md`; the tested reference is
//! `modules/hello`. In short: implement [`Module`] (`name` + `routes` are
//! required), list it in the binary's `modules()`, and handlers extract
//! [`PageContext`] / [`AuthContext`] / `State<AppState>` / [`Ext`].
//! Mutating handlers put `(page.csrf_input())` in the `<form>` (HTMX gets
//! the header automatically). Return `WebResult<T>`; redirect with a message
//! via `redirect_with_flash`.
//!
//! ## Assets
//! The shell references `/plugins/...` and `/dist/...` (same relative
//! paths the PHP app used, made absolute). They are served from
//! `Config::asset_dir` (`ASSET_DIR`) when it has a `dist/` directory, else
//! from `Config::embedded_assets` (the CE binary compiles its assets in).
//! htmx is expected at `Config::htmx_src` (default `/dist/js/htmx.min.js`).

pub mod components;
pub mod compose;
pub mod config;
pub mod cookies;
pub mod csrf;
pub mod error;
pub mod extensions;
pub mod flash;
pub mod layout;
pub mod module;
pub mod password;
pub mod proxy;
pub mod scan;
pub mod session;
pub mod state;
pub mod token;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use components::{
    confirm_delete_modal, csrf_input, delete_button, flash_alerts, pagination_links,
};
pub use compose::{build, validate, ComposeError};
pub use config::{Config, Layout};
pub use error::{WebError, WebResult};
pub use extensions::{Ext, Extensions};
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

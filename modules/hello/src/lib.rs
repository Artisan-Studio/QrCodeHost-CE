//! # qr-mod-hello: the reference module
//!
//! Not composed into the CE binary. It exists to show, in the fewest lines
//! that still compile and are tested, every hook of [`qr_web::Module`]:
//!
//! | hook | used here for |
//! |---|---|
//! | `name` | `"hello"`, the id used in logs and migration ids |
//! | `depends_on` | needs `auth` composed first |
//! | `startup_check` | refuses to boot without a registered [`Greeter`] |
//! | `routes` | `GET/POST /hello`, behind login + CSRF |
//! | `public_routes` | `GET /hello/ping`, no auth |
//! | `nav` | a grouped sidebar entry, visible to Admin and up |
//! | `migrations` | one table, SQLite and Postgres SQL |
//!
//! and the three ways a handler reaches things: [`qr_web::PageContext`] (the
//! logged-in user + layout), `State<AppState>` (core repositories), and
//! [`qr_web::Ext`] (a service the binary registered, here [`Greeter`]).
//! Read it top to bottom; then copy the crate to start a new module.

use axum::extract::Form;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use maud::{html, Markup};
use qr_core::Role;
use qr_web::{
    redirect_with_flash, AppState, Ext, FlashMessage, Migration, Migrations, Module, NavEntry,
    PageContext, WebResult,
};
use serde::Deserialize;

/// A service this module needs and the binary provides. In the hosted
/// edition this is where a gRPC client or billing provider would sit.
pub struct Greeter {
    pub greeting: String,
}

#[derive(Default)]
pub struct HelloModule;

const SQLITE: &[Migration] = &[Migration {
    version: "0001_init",
    sql: "CREATE TABLE IF NOT EXISTS hello_greetings (id INTEGER PRIMARY KEY, who TEXT NOT NULL);",
}];
const POSTGRES: &[Migration] = &[Migration {
    version: "0001_init",
    sql:
        "CREATE TABLE IF NOT EXISTS hello_greetings (id BIGSERIAL PRIMARY KEY, who TEXT NOT NULL);",
}];

impl Module for HelloModule {
    fn name(&self) -> &'static str {
        "hello"
    }

    fn depends_on(&self) -> &'static [&'static str] {
        &["auth"]
    }

    fn startup_check(&self, state: &AppState) -> Result<(), String> {
        if state.ext.contains::<Greeter>() {
            Ok(())
        } else {
            Err("register a `Greeter` in AppState::ext".into())
        }
    }

    /// Everything here runs only for a logged-in user; POSTs also need the
    /// CSRF token. The composer applies both, the module does nothing.
    fn routes(&self) -> Router<AppState> {
        Router::new().route("/hello", get(page).post(submit))
    }

    /// No session, no CSRF. Do not trust cookies in these handlers.
    fn public_routes(&self) -> Router<AppState> {
        Router::new().route("/hello/ping", get(|| async { "pong" }))
    }

    fn nav(&self) -> Vec<NavEntry> {
        vec![NavEntry::new("Say hello", "/hello")
            .icon("far fa-circle")
            .group("Hello", "fa-hand-peace")
            .order(90)
            .required_role(Role::Admin)]
    }

    fn migrations(&self) -> Migrations {
        Migrations {
            sqlite: SQLITE,
            postgres: POSTGRES,
        }
    }
}

async fn page(page: PageContext, Ext(greeter): Ext<Greeter>) -> Markup {
    let body = html! {
        p { (greeter.greeting) ", " (page.auth.username) "!" }
        form method="post" action="/hello" {
            (page.csrf_input())
            input type="text" name="who" class="form-control" placeholder="Who?";
            button type="submit" class="btn btn-primary mt-2" { "Greet" }
        }
    };
    page.render("Hello", body)
}

#[derive(Deserialize)]
struct Who {
    who: String,
}

async fn submit(Ext(greeter): Ext<Greeter>, Form(f): Form<Who>) -> WebResult<Response> {
    let who = f.who.trim();
    let msg = if who.is_empty() {
        FlashMessage::failure("Who should I greet?")
    } else {
        FlashMessage::success(format!("{}, {who}!", greeter.greeting))
    };
    Ok(redirect_with_flash("/hello", msg))
}

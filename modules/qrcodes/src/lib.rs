//! # qr-mod-qrcodes
//!
//! Dynamic + static QR code management, the image endpoint, bulk actions
//! and the public resolver.
//!
//! | method | path                          | auth | what                                  |
//! |--------|-------------------------------|------|---------------------------------------|
//! | GET    | `/dynamic_qrcodes`            | yes  | list (search/sort/page)               |
//! | GET    | `/dynamic_qrcode`             | yes  | add form; `?edit=true&id=N` edit form |
//! | POST   | `/dynamic_qrcode`             | yes  | create                                |
//! | POST   | `/dynamic_qrcode/:id`         | yes  | update                                |
//! | POST   | `/dynamic_qrcodes/delete`     | yes  | delete (`del_id`)                     |
//! | GET    | `/static_qrcodes`             | yes  | list                                  |
//! | GET    | `/static_qrcode`              | yes  | pick a type; `?edit=true&id=N` edit   |
//! | GET    | `/static_qrcode/new/:type`    | yes  | form for one of the 14 types          |
//! | POST   | `/static_qrcode/new/:type`    | yes  | create                                |
//! | POST   | `/static_qrcode/:id`          | yes  | update label / owner / render options |
//! | POST   | `/static_qrcodes/delete`      | yes  | delete (`del_id`)                     |
//! | POST   | `/qrcodes/bulk`               | yes  | bulk delete / zip download            |
//! | GET    | `/qrcodes/:id/image`          | yes  | rendered image (`?download=1`)        |
//! | GET    | `/r/:identifier`              | no   | resolver: 302 to the target           |
//! | GET    | `/read.php?id=`               | no   | legacy resolver URL of the PHP app    |

mod bulk;
mod common;
mod data;
mod dynamic;
mod image;
mod list;
mod resolver;
mod static_qr;
mod view;

use axum::routing::{get, post};
use axum::Router;
use qr_web::{AppState, Module, NavEntry};

#[derive(Default)]
pub struct QrcodesModule;

impl Module for QrcodesModule {
    fn name(&self) -> &'static str {
        "qrcodes"
    }

    fn routes(&self) -> Router<AppState> {
        Router::new()
            .route("/dynamic_qrcodes", get(list::dynamic_list))
            .route("/dynamic_qrcode", get(dynamic::form).post(dynamic::create))
            .route("/dynamic_qrcode/:id", post(dynamic::update))
            .route("/dynamic_qrcodes/delete", post(dynamic::delete))
            .route("/static_qrcodes", get(list::static_list))
            .route("/static_qrcode", get(static_qr::index))
            .route(
                "/static_qrcode/new/:ty",
                get(static_qr::new_form).post(static_qr::create),
            )
            .route("/static_qrcode/:id", post(static_qr::update))
            .route("/static_qrcodes/delete", post(static_qr::delete))
            .route("/qrcodes/bulk", post(bulk::bulk))
            .route("/qrcodes/:id/image", get(image::image))
    }

    fn public_routes(&self) -> Router<AppState> {
        Router::new()
            .route("/r/:identifier", get(resolver::by_path))
            .route("/read.php", get(resolver::legacy))
    }

    fn nav(&self) -> Vec<NavEntry> {
        vec![
            NavEntry::new("List all", "/dynamic_qrcodes")
                .icon("far fa-circle")
                .group("Dynamic Qr codes", "fa-qrcode")
                .order(20),
            NavEntry::new("Add new", "/dynamic_qrcode")
                .icon("far fa-circle")
                .group("Dynamic Qr codes", "fa-qrcode")
                .order(21),
            NavEntry::new("List all", "/static_qrcodes")
                .icon("far fa-circle")
                .group("Static Qr codes", "fa-qrcode")
                .order(30),
            NavEntry::new("Add new", "/static_qrcode")
                .icon("far fa-circle")
                .group("Static Qr codes", "fa-qrcode")
                .order(31),
        ]
    }
}

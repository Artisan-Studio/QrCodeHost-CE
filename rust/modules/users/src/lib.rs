//! STUB: owned and filled in by the users/dashboard agent. The public name
//! `UsersModule` (Default) is the contract the qr-ce binary composes.
use axum::Router;
use qr_web::{AppState, Module};

#[derive(Default)]
pub struct UsersModule;

impl Module for UsersModule {
    fn name(&self) -> &'static str { "users" }
    fn routes(&self) -> Router<AppState> { Router::new() }
}

//! STUB: owned and filled in by the users/dashboard agent. The public name
//! `DashboardModule` (Default) is the contract the qr-ce binary composes.
use axum::Router;
use qr_web::{AppState, Module};

#[derive(Default)]
pub struct DashboardModule;

impl Module for DashboardModule {
    fn name(&self) -> &'static str { "dashboard" }
    fn routes(&self) -> Router<AppState> { Router::new() }
}

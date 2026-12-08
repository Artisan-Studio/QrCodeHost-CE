//! STUB: owned and filled in by the qrcodes-module agent. The public name
//! `QrcodesModule` (Default) is the contract the qr-ce binary composes.
use axum::Router;
use qr_web::{AppState, Module};

#[derive(Default)]
pub struct QrcodesModule;

impl Module for QrcodesModule {
    fn name(&self) -> &'static str { "qrcodes" }
    fn routes(&self) -> Router<AppState> { Router::new() }
}

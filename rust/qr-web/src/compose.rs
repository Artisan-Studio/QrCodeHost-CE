//! The composer: turns a list of modules + `AppState` into one `Router`.

use crate::flash::flash_middleware;
use crate::layout::SharedNav;
use crate::module::{Module, NavEntry};
use crate::session::auth_middleware;
use crate::state::AppState;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::Response;
use axum::routing::get;
use axum::{Extension, Router};
use std::sync::Arc;
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

/// Build the application router.
///
/// ```text
///   /healthz                 no auth, no DB
///   /plugins/*, /dist/*      static AdminLTE assets from Config::asset_dir
///   module.public_routes()   NO auth/CSRF stack
///   module.routes()          session-load -> TenantContext -> CSRF
/// ```
/// Applying migrations is NOT done here (qr-web has no sqlx): the binary
/// calls `MigrationRunner::plan` and applies the result before serving.
pub async fn build(modules: Vec<Box<dyn Module>>, state: AppState) -> Router {
    let mut nav: Vec<(i32, &'static str, NavEntry)> = Vec::new();
    let mut authed: Router<AppState> = Router::new();
    let mut public: Router<AppState> = Router::new();
    for m in &modules {
        tracing::info!(module = m.name(), "composing module");
        authed = authed.merge(m.routes());
        public = public.merge(m.public_routes());
        nav.extend(m.nav().into_iter().map(|e| (e.order, m.name(), e)));
    }
    nav.sort_by(|a, b| (a.0, a.1, a.2.label.as_str()).cmp(&(b.0, b.1, b.2.label.as_str())));
    let nav = SharedNav(Arc::new(nav.into_iter().map(|(_, _, e)| e).collect()));

    // Auth stack wraps ONLY the authenticated routes, and must be applied
    // before merging the public ones.
    let authed = authed.layer(from_fn_with_state(state.clone(), auth_middleware));

    let assets = state.config.asset_dir.clone();
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .nest_service("/plugins", ServeDir::new(assets.join("plugins")))
        .nest_service("/dist", ServeDir::new(assets.join("dist")))
        .merge(public)
        .merge(authed)
        .layer(from_fn(flash_middleware))
        .layer(from_fn(security_headers))
        .layer(Extension(nav))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "SAMEORIGIN"),
        ("referrer-policy", "same-origin"),
    ] {
        h.entry(HeaderName::from_static(k))
            .or_insert(HeaderValue::from_static(v));
    }
    resp
}

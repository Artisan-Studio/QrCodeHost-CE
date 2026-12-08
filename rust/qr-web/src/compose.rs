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
    // A bad composition is a programming/deployment error: fail at boot
    // with a precise message rather than serve a half-wired app.
    if let Err(e) = validate(&modules, &state) {
        panic!("invalid module composition: {e}");
    }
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
    let mut root = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/favicon.ico",
            get(|| async { axum::response::Redirect::temporary("/dist/img/Symbol_WhiteBlue.png") }),
        );
    match state.config.embedded_assets {
        Some(lookup) if !assets.join("dist").is_dir() => {
            root = root
                .route(
                    "/plugins/*path",
                    get(move |p| embedded(lookup, "plugins", p)),
                )
                .route("/dist/*path", get(move |p| embedded(lookup, "dist", p)))
                .route(
                    "/plugins/",
                    get(|| async { axum::http::StatusCode::NOT_FOUND }),
                )
                .route(
                    "/dist/",
                    get(|| async { axum::http::StatusCode::NOT_FOUND }),
                );
        }
        // On-disk assets (or none at all: ServeDir then answers 404 rather
        // than letting the auth fallback redirect asset requests to /login).
        _ => {
            root = root
                .nest_service("/plugins", ServeDir::new(assets.join("plugins")))
                .nest_service("/dist", ServeDir::new(assets.join("dist")));
        }
    }
    root.merge(public)
        .merge(authed)
        .layer(from_fn(flash_middleware))
        .layer(from_fn(security_headers))
        .layer(Extension(nav))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Why a module list cannot be composed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ComposeError {
    #[error("module `{0}` appears more than once")]
    Duplicate(&'static str),
    #[error("module `{module}` depends on `{dep}`, which is not in the composition")]
    MissingDependency {
        module: &'static str,
        dep: &'static str,
    },
    #[error("module `{module}` depends on `{dep}`, which must be listed before it")]
    DependencyOrder {
        module: &'static str,
        dep: &'static str,
    },
    #[error("module `{module}` startup check failed: {reason}")]
    StartupCheck {
        module: &'static str,
        reason: String,
    },
}

/// Checks a composition: unique names, every `depends_on` present and listed
/// earlier, every `startup_check` passing. `build` calls this; binaries and
/// tests may call it to get an error instead of a panic.
pub fn validate(modules: &[Box<dyn Module>], state: &AppState) -> Result<(), ComposeError> {
    let mut seen: Vec<&'static str> = Vec::new();
    for m in modules {
        if seen.contains(&m.name()) {
            return Err(ComposeError::Duplicate(m.name()));
        }
        for dep in m.depends_on() {
            if !seen.contains(dep) {
                return Err(if modules.iter().any(|o| o.name() == *dep) {
                    ComposeError::DependencyOrder {
                        module: m.name(),
                        dep,
                    }
                } else {
                    ComposeError::MissingDependency {
                        module: m.name(),
                        dep,
                    }
                });
            }
        }
        m.startup_check(state)
            .map_err(|reason| ComposeError::StartupCheck {
                module: m.name(),
                reason,
            })?;
        seen.push(m.name());
    }
    Ok(())
}

async fn embedded(
    lookup: crate::config::EmbeddedLookup,
    root: &str,
    axum::extract::Path(path): axum::extract::Path<String>,
) -> Response {
    use axum::response::IntoResponse;
    if path.split('/').any(|s| s == ".." || s.is_empty()) {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    }
    match lookup(&format!("{root}/{path}")) {
        Some((ct, bytes)) => (
            [
                (axum::http::header::CONTENT_TYPE, ct),
                (axum::http::header::CACHE_CONTROL, "public, max-age=3600"),
            ],
            bytes,
        )
            .into_response(),
        None => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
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

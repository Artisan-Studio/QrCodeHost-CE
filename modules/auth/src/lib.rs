//! # qr-mod-auth
//!
//! Login / logout / remember-me for the platform.
//!
//! Public routes (no auth stack):
//! * `GET  /login`  AdminLTE login box (redirects to `/` if already logged in)
//! * `POST /login`  fields `username` (username OR email), `password`,
//!   `remember` (checkbox). Always issues a NEW session id; generic error;
//!   per-IP+identifier throttle (see [`throttle`]).
//! * `POST /logout` requires the session's CSRF token (form field
//!   `csrf_token` or `X-CSRF-Token`); deletes the server-side session and
//!   remember-me series and clears both cookies.
//!
//! When `AppState::mailer` is set, the email-link flows in [`email_flows`]
//! are also active (`/forgot-password`, `/reset-password`, `/verify-email`,
//! `/resend-verification`); without a mailer those routes answer 404 and the
//! login page has no "forgot password" link.
//!
//! Also exports [`seed_super_user`] for the binary's startup.

pub mod throttle;
mod view;

mod email_flows;
pub use email_flows::send_verification;

use axum::body::Bytes;
use axum::extract::{Form, State};
use axum::http::{header, request::Parts, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use qr_core::{Error, NewUser, Result, Role, TenantContext, User, UserId, UserPatch};
use qr_web::cookies::append_set_cookies;
use qr_web::flash::{redirect_with_flash, FlashMessage, Flashes};
use qr_web::{
    authenticate, csrf, dummy_hash, end_session, hash_password, start_session, verify_password,
    AppState, Module, WebError,
};
use serde::Deserialize;
use std::sync::Arc;
use throttle::LoginThrottle;

const MAX_IDENTIFIER: usize = 255;
const MAX_PASSWORD: usize = 1024;
const GENERIC_FAILURE: &str = "Invalid username or password";

/// The auth module. Cloning shares the throttle state.
#[derive(Clone, Default)]
pub struct AuthModule {
    throttle: Arc<LoginThrottle>,
    /// Counts every POST to the email-link endpoints, per IP.
    mail_throttle: Arc<LoginThrottle>,
}

impl AuthModule {
    /// Custom throttle (tests, or a stricter policy).
    pub fn with_throttle(throttle: LoginThrottle) -> Self {
        AuthModule {
            throttle: Arc::new(throttle),
            ..Default::default()
        }
    }

    /// Custom throttle for the email-link POST endpoints (default: 10
    /// requests / 15 minutes per IP and endpoint).
    pub fn with_mail_throttle(mut self, throttle: LoginThrottle) -> Self {
        self.mail_throttle = Arc::new(throttle);
        self
    }
}

#[derive(Clone)]
pub(crate) struct AuthRouteState {
    throttle: Arc<LoginThrottle>,
    pub(crate) mail_throttle: Arc<LoginThrottle>,
}

impl AuthModule {
    fn route_state(&self) -> AuthRouteState {
        AuthRouteState {
            throttle: self.throttle.clone(),
            mail_throttle: self.mail_throttle.clone(),
        }
    }
}

impl Module for AuthModule {
    fn name(&self) -> &'static str {
        "auth"
    }

    fn routes(&self) -> Router<AppState> {
        email_flows::authed_routes(self.route_state())
    }

    fn public_routes(&self) -> Router<AppState> {
        // The throttle is captured by the handler closures so AppState stays
        // the single shared state type.
        let st = self.route_state();
        let flows = email_flows::public_routes(st.clone());
        Router::new()
            .merge(flows)
            .route("/login", get(login_get))
            .route(
                "/login",
                post(
                    move |state: State<AppState>, parts: Parts, form: Form<LoginForm>| {
                        let st = st.clone();
                        async move { login_post(st, state, parts, form).await }
                    },
                ),
            )
            .route("/logout", post(logout_post))
    }
}

async fn login_get(
    State(state): State<AppState>,
    parts: Parts,
    Flashes(flashes): Flashes,
) -> Response {
    match authenticate(&state, &parts.headers).await {
        Ok(out) => {
            let mut resp = if out.auth.is_some() {
                Redirect::to("/").into_response()
            } else {
                view::login_page(&state.config, &flashes, state.mailer.is_some()).into_response()
            };
            append_set_cookies(resp.headers_mut(), &out.set_cookies);
            no_store(&mut resp);
            resp
        }
        Err(e) => WebError(e).into_response(),
    }
}

fn no_store(resp: &mut Response) {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

#[derive(Deserialize)]
struct LoginForm {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    remember: Option<String>,
}

async fn login_post(
    st: AuthRouteState,
    State(state): State<AppState>,
    parts: Parts,
    Form(form): Form<LoginForm>,
) -> Response {
    match do_login(&st, &state, &parts, form).await {
        Ok(r) => r,
        Err(e) => WebError(e).into_response(),
    }
}

async fn do_login(
    st: &AuthRouteState,
    state: &AppState,
    parts: &Parts,
    form: LoginForm,
) -> Result<Response> {
    let identifier = form.username.trim();
    let fail = |msg: &str| redirect_with_flash("/login", FlashMessage::failure(msg));
    if identifier.is_empty()
        || identifier.len() > MAX_IDENTIFIER
        || form.password.is_empty()
        || form.password.len() > MAX_PASSWORD
    {
        return Ok(fail(GENERIC_FAILURE));
    }
    let ip = qr_web::proxy::client_ip(&parts.headers, &parts.extensions, state.config.trust_proxy);
    let key = LoginThrottle::key(&ip, identifier);
    if st.throttle.is_blocked(&key) {
        tracing::warn!(%ip, "login throttled");
        let mut resp = view::login_page_status(
            &state.config,
            &[FlashMessage::failure(
                "Too many failed attempts. Please try again later.",
            )],
            state.mailer.is_some(),
            StatusCode::TOO_MANY_REQUESTS,
        );
        no_store(&mut resp);
        return Ok(resp);
    }

    let user = state.users.find_by_login_identifier(identifier).await?;
    // Always do one hash verification so unknown users cost the same.
    let verdict = match &user {
        Some(u) => verify_password(&form.password, &u.password_hash),
        None => verify_password(&form.password, dummy_hash()),
    };
    let user = match user {
        Some(u) if verdict.valid => u,
        _ => {
            st.throttle.record_failure(&key);
            return Ok(fail(GENERIC_FAILURE));
        }
    };
    st.throttle.clear(&key);

    if verdict.needs_rehash {
        // Best effort: upgrade legacy bcrypt / weak argon2 hashes.
        match hash_password(&form.password) {
            Ok(h) => {
                let ctx = TenantContext {
                    tenant_id: user.tenant_id,
                    actor: user.id,
                    role: user.role,
                };
                let patch = UserPatch {
                    password_hash: Some(h),
                    ..Default::default()
                };
                if let Err(e) = state.users.update(&ctx, user.id, patch).await {
                    tracing::warn!(error = %e, "password rehash failed");
                }
            }
            Err(e) => tracing::warn!(error = %e, "password rehash failed"),
        }
    }

    let remember = form.remember.is_some();
    let cookies = start_session(state, &parts.headers, &user, remember).await?;
    let mut resp = Redirect::to("/").into_response();
    append_set_cookies(resp.headers_mut(), &cookies);
    no_store(&mut resp);
    Ok(resp)
}

async fn logout_post(State(state): State<AppState>, parts: Parts, body: Bytes) -> Response {
    match do_logout(&state, &parts, &body).await {
        Ok(r) => r,
        Err(e) => WebError(e).into_response(),
    }
}

async fn do_logout(state: &AppState, parts: &Parts, body: &[u8]) -> Result<Response> {
    let out = authenticate(state, &parts.headers).await?;
    if let Some(auth) = &out.auth {
        let presented = parts
            .headers
            .get(csrf::HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .or_else(|| form_urlencoded_field(body, csrf::FIELD));
        let ok = presented
            .map(|p| csrf::tokens_match(&auth.csrf_token, &p))
            .unwrap_or(false);
        if !ok {
            return Err(Error::Forbidden);
        }
    }
    // Delete whatever the cookies name (even if the session already lapsed).
    let cookies = end_session(state, &parts.headers).await?;
    let mut resp = redirect_with_flash("/login", FlashMessage::info("You have been logged out."));
    append_set_cookies(resp.headers_mut(), &cookies);
    no_store(&mut resp);
    Ok(resp)
}

fn form_urlencoded_field(body: &[u8], name: &str) -> Option<String> {
    form_urlencoded::parse(body)
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

/// Create the first Super user if the (default) tenant has none.
///
/// Returns `Ok(Some(user))` when created, `Ok(None)` when a Super user
/// already exists. `Invalid` if username/password are empty. Idempotent,
/// so the binary can call it on every start.
pub async fn seed_super_user(
    state: &AppState,
    username: &str,
    password: &str,
) -> Result<Option<User>> {
    let username = username.trim();
    if username.is_empty() || password.is_empty() {
        return Err(Error::Invalid(
            "admin username and password must not be empty".into(),
        ));
    }
    let tenant = state.tenants.ensure_default().await?;
    let ctx = TenantContext {
        tenant_id: tenant.id,
        actor: UserId(0),
        role: Role::Super,
    };
    if state
        .users
        .list_all(&ctx)
        .await?
        .iter()
        .any(|u| u.role == Role::Super)
    {
        return Ok(None);
    }
    let hash = hash_password(password).map_err(Error::Storage)?;
    let user = state
        .users
        .create(
            &ctx,
            NewUser {
                username: username.to_owned(),
                email: None,
                password_hash: hash,
                role: Role::Super,
            },
        )
        .await?;
    tracing::info!(username, "seeded first super user");
    Ok(Some(user))
}

/// [`seed_super_user`] from env `ADMIN_USERNAME` / `ADMIN_PASSWORD`.
/// When either is unset/empty: does nothing (logs a warning if the tenant
/// has no Super user) and returns `Ok(None)`.
pub async fn seed_super_user_from_env(state: &AppState) -> Result<Option<User>> {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    match (get("ADMIN_USERNAME"), get("ADMIN_PASSWORD")) {
        (Some(u), Some(p)) => seed_super_user(state, &u, &p).await,
        _ => {
            tracing::warn!("ADMIN_USERNAME/ADMIN_PASSWORD not set; no super user seeded");
            Ok(None)
        }
    }
}

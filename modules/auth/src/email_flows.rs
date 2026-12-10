//! Email-link flows: forgot/reset password and address verification.
//!
//! Active only when `AppState::mailer` is `Some`; otherwise every route here
//! answers 404 (CE without a mailer behaves as if they did not exist).
//!
//! * `GET/POST /forgot-password`: always answers the same page, whether or
//!   not the address has an account.
//! * `GET/POST /reset-password?token=`: the GET only shows the form (the
//!   token is validated and consumed by the POST).
//! * `GET /verify-email?token=`: consumes a verify token and stamps the user.
//! * `POST /resend-verification` (logged in, CSRF protected).
//!
//! Reset links carry `{tenant_id}.{secret}`: the token table only yields a
//! user id, and the tenant is needed to build a `TenantContext`. The whole
//! string is hashed for storage; the tenant prefix is cross-checked against
//! the user row after the token is consumed.

use crate::{view, AuthRouteState};
use axum::extract::{Form, Query, State};
use axum::http::{header, request::Parts, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{Duration, Utc};
use maud::html;
use qr_core::{
    Email, Error, NewAuthToken, Result, Role, TenantContext, TenantId, TokenPurpose, User,
    UserPatch,
};
use qr_web::flash::{redirect_with_flash, FlashMessage};
use qr_web::{hash_password, hash_token, random_token, AppState, AuthContext, WebError};
use serde::Deserialize;

const RESET_TTL_HOURS: i64 = 1;
const VERIFY_TTL_HOURS: i64 = 48;
const MAX_EMAIL: usize = 255;
// Same policy as the users module (qr-mod-users validate::password).
const MIN_PASSWORD: usize = 8;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_TOKEN: usize = 200;

const SENT_MSG: &str = "If that address has an account, we have emailed a link to reset the password. The link works for one hour.";
const BAD_LINK: &str = "This link is invalid or has expired. Please request a new one.";

fn mail_enabled(state: &AppState) -> Result<()> {
    if state.mailer.is_some() {
        Ok(())
    } else {
        Err(Error::NotFound)
    }
}

fn no_store(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn base(state: &AppState) -> String {
    state.config.base_url.trim_end_matches('/').to_owned()
}

fn url_enc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Throttle by IP and endpoint; every request counts. `true` = rejected.
fn throttled(st: &AuthRouteState, state: &AppState, parts: &Parts, scope: &str) -> bool {
    let ip = qr_web::proxy::client_ip(&parts.headers, &parts.extensions, state.config.trust_proxy);
    let key = crate::throttle::LoginThrottle::key(&ip, scope);
    if st.mail_throttle.is_blocked(&key) {
        tracing::warn!(%ip, scope, "email flow throttled");
        return true;
    }
    st.mail_throttle.record_failure(&key);
    false
}

fn too_many(state: &AppState) -> Response {
    no_store(
        (
            StatusCode::TOO_MANY_REQUESTS,
            view::notice_page(
                &state.config,
                "Too many requests",
                "Too many requests. Please try again later.",
            ),
        )
            .into_response(),
    )
}

fn bad_link(state: &AppState) -> Response {
    no_store(
        (
            StatusCode::BAD_REQUEST,
            view::notice_page(&state.config, "Link expired", BAD_LINK),
        )
            .into_response(),
    )
}

fn respond(r: Result<Response>) -> Response {
    r.unwrap_or_else(|e| WebError(e).into_response())
}

/// Store a token for `user` and return its raw secret.
async fn issue(
    state: &AppState,
    user: &User,
    purpose: TokenPurpose,
    ttl: Duration,
    secret: String,
) -> Result<String> {
    state
        .tokens
        .issue_token(&NewAuthToken {
            user_id: user.id,
            purpose,
            token_hash: hash_token(&secret),
            expires_at: Utc::now() + ttl,
        })
        .await?;
    Ok(secret)
}

/// Email `user` a link confirming their address (token valid 48 hours).
///
/// `base_url` is the public origin, e.g. `state.config.base_url`. A no-op
/// when no mailer is configured or the user has no email address. Errors
/// mean the token could not be stored or the mailer refused the message;
/// signup callers should log rather than fail the signup.
pub async fn send_verification(state: &AppState, user: &User, base_url: &str) -> Result<()> {
    let (Some(mailer), Some(to)) = (&state.mailer, &user.email) else {
        return Ok(());
    };
    let secret = issue(
        state,
        user,
        TokenPurpose::VerifyEmail,
        Duration::hours(VERIFY_TTL_HOURS),
        random_token(),
    )
    .await?;
    let link = format!(
        "{}/verify-email?token={}",
        base_url.trim_end_matches('/'),
        url_enc(&secret)
    );
    let app = &state.config.app_name;
    let text = format!(
        "Hello {},\n\nPlease confirm your email address for {app} by opening this link:\n\n{link}\n\nThe link works for {VERIFY_TTL_HOURS} hours. If you did not create an account, ignore this message.\n",
        user.username
    );
    let html = html! {
        p { "Hello " (user.username) "," }
        p { "Please confirm your email address for " (app) ":" }
        p { a href=(link) { "Confirm email address" } }
        p { "The link works for " (VERIFY_TTL_HOURS) " hours. If you did not create an account, ignore this message." }
    }
    .into_string();
    mailer
        .send(&Email {
            to: to.clone(),
            subject: format!("Confirm your email address for {app}"),
            text,
            html: Some(html),
        })
        .await
}

async fn send_reset(state: &AppState, user: &User, to: &str) -> Result<()> {
    let Some(mailer) = &state.mailer else {
        return Ok(());
    };
    let secret = issue(
        state,
        user,
        TokenPurpose::ResetPassword,
        Duration::hours(RESET_TTL_HOURS),
        format!("{}.{}", user.tenant_id.0, random_token()),
    )
    .await?;
    let link = format!("{}/reset-password?token={}", base(state), url_enc(&secret));
    let app = &state.config.app_name;
    let text = format!(
        "Hello {},\n\nSomeone asked to reset the password for your {app} account. To choose a new password open this link:\n\n{link}\n\nThe link works once and expires in {RESET_TTL_HOURS} hour. If this was not you, ignore this message; your password is unchanged.\n",
        user.username
    );
    let html = html! {
        p { "Hello " (user.username) "," }
        p { "Someone asked to reset the password for your " (app) " account." }
        p { a href=(link) { "Choose a new password" } }
        p { "The link works once and expires in " (RESET_TTL_HOURS) " hour. If this was not you, ignore this message; your password is unchanged." }
    }
    .into_string();
    mailer
        .send(&Email {
            to: to.to_owned(),
            subject: format!("Reset your {app} password"),
            text,
            html: Some(html),
        })
        .await
}

// ---- forgot password -------------------------------------------------

async fn forgot_get(State(state): State<AppState>) -> Response {
    respond(
        mail_enabled(&state).map(|_| no_store(view::forgot_form(&state.config).into_response())),
    )
}

#[derive(Deserialize)]
struct ForgotForm {
    #[serde(default)]
    email: String,
}

async fn forgot_post(
    st: AuthRouteState,
    state: AppState,
    parts: Parts,
    form: ForgotForm,
) -> Response {
    if let Err(e) = mail_enabled(&state) {
        return WebError(e).into_response();
    }
    if throttled(&st, &state, &parts, "forgot") {
        return too_many(&state);
    }
    let email = form.email.trim();
    if !email.is_empty() && email.len() <= MAX_EMAIL {
        // Failures are logged, never shown: the response must not depend on
        // whether the account exists.
        match state.users.find_by_email(email).await {
            Ok(Some(user)) => {
                if let Err(e) = send_reset(&state, &user, email).await {
                    tracing::warn!(error = %e, "password reset email failed");
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "password reset lookup failed"),
        }
    }
    no_store(view::notice_page(&state.config, "Check your email", SENT_MSG).into_response())
}

// ---- reset password --------------------------------------------------

#[derive(Deserialize)]
struct TokenQuery {
    #[serde(default)]
    token: String,
}

async fn reset_get(State(state): State<AppState>, Query(q): Query<TokenQuery>) -> Response {
    if let Err(e) = mail_enabled(&state) {
        return WebError(e).into_response();
    }
    if q.token.is_empty() || q.token.len() > MAX_TOKEN {
        return bad_link(&state);
    }
    no_store(view::reset_form(&state.config, &q.token, None).into_response())
}

#[derive(Deserialize)]
struct ResetForm {
    #[serde(default)]
    token: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    confirm: String,
}

fn password_problem(pw: &str) -> Option<String> {
    if pw.chars().count() < MIN_PASSWORD {
        Some(format!(
            "Password must be at least {MIN_PASSWORD} characters"
        ))
    } else if pw.len() > MAX_PASSWORD_BYTES {
        Some("Password is too long".into())
    } else {
        None
    }
}

async fn reset_post(
    st: AuthRouteState,
    state: AppState,
    parts: Parts,
    form: ResetForm,
) -> Response {
    respond(do_reset(&st, &state, &parts, form).await)
}

async fn do_reset(
    st: &AuthRouteState,
    state: &AppState,
    parts: &Parts,
    form: ResetForm,
) -> Result<Response> {
    mail_enabled(state)?;
    if throttled(st, state, parts, "reset") {
        return Ok(too_many(state));
    }
    if form.token.is_empty() || form.token.len() > MAX_TOKEN {
        return Ok(bad_link(state));
    }
    // Policy checks come BEFORE consuming, so a typo does not burn the link.
    let problem = if form.password != form.confirm {
        Some("The passwords do not match".to_owned())
    } else {
        password_problem(&form.password)
    };
    if let Some(p) = problem {
        return Ok(no_store(
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                view::reset_form(&state.config, &form.token, Some(&p)),
            )
                .into_response(),
        ));
    }
    let Some(user_id) = state
        .tokens
        .consume_token(
            TokenPurpose::ResetPassword,
            &hash_token(&form.token),
            Utc::now(),
        )
        .await?
    else {
        return Ok(bad_link(state));
    };
    let Some(tenant) = form
        .token
        .split_once('.')
        .and_then(|(t, _)| t.parse::<i64>().ok())
        .map(TenantId)
    else {
        return Ok(bad_link(state));
    };
    // Acting Super context for the user's own tenant (the token proved
    // control of the mailbox; there is no logged-in actor).
    let ctx = TenantContext {
        tenant_id: tenant,
        actor: user_id,
        role: Role::Super,
    };
    if state.users.get(&ctx, user_id).await?.is_none() {
        return Ok(bad_link(state));
    }
    let hash = hash_password(&form.password).map_err(Error::Storage)?;
    state
        .users
        .update(
            &ctx,
            user_id,
            UserPatch {
                password_hash: Some(hash),
                ..Default::default()
            },
        )
        .await?;
    state.sessions.delete_all_for_user(user_id).await?;
    state.remember.revoke_all_for_user(user_id).await?;
    Ok(no_store(redirect_with_flash(
        "/login",
        FlashMessage::success("Your password has been changed. Please sign in."),
    )))
}

// ---- email verification ----------------------------------------------

async fn verify_get(State(state): State<AppState>, Query(q): Query<TokenQuery>) -> Response {
    respond(do_verify(&state, q).await)
}

async fn do_verify(state: &AppState, q: TokenQuery) -> Result<Response> {
    mail_enabled(state)?;
    if q.token.is_empty() || q.token.len() > MAX_TOKEN {
        return Ok(bad_link(state));
    }
    let now = Utc::now();
    let Some(user_id) = state
        .tokens
        .consume_token(TokenPurpose::VerifyEmail, &hash_token(&q.token), now)
        .await?
    else {
        return Ok(bad_link(state));
    };
    state.users.set_email_verified(user_id, now).await?;
    Ok(no_store(
        view::notice_page(
            &state.config,
            "Email confirmed",
            "Thank you, your email address is confirmed.",
        )
        .into_response(),
    ))
}

async fn resend_post(
    st: AuthRouteState,
    state: AppState,
    parts: Parts,
    auth: AuthContext,
) -> Response {
    respond(do_resend(&st, &state, &parts, &auth).await)
}

async fn do_resend(
    st: &AuthRouteState,
    state: &AppState,
    parts: &Parts,
    auth: &AuthContext,
) -> Result<Response> {
    mail_enabled(state)?;
    if throttled(st, state, parts, &format!("resend:{}", auth.ctx.actor.0)) {
        return Ok(too_many(state));
    }
    let Some(user) = state.users.get(&auth.ctx, auth.ctx.actor).await? else {
        return Err(Error::Unauthorized);
    };
    let msg = if user.email.is_none() {
        FlashMessage::failure("Your account has no email address.")
    } else if user.email_verified_at.is_some() {
        FlashMessage::info("Your email address is already confirmed.")
    } else {
        send_verification(state, &user, &base(state)).await?;
        FlashMessage::success("We have sent you a confirmation link.")
    };
    Ok(no_store(redirect_with_flash("/", msg)))
}

// ---- routing -----------------------------------------------------------

pub(crate) fn public_routes(st: AuthRouteState) -> Router<AppState> {
    let (s1, s2) = (st.clone(), st);
    Router::new()
        .route("/forgot-password", get(forgot_get))
        .route(
            "/forgot-password",
            post(
                move |State(state): State<AppState>, parts: Parts, Form(f): Form<ForgotForm>| {
                    let st = s1.clone();
                    async move { forgot_post(st, state, parts, f).await }
                },
            ),
        )
        .route("/reset-password", get(reset_get))
        .route(
            "/reset-password",
            post(
                move |State(state): State<AppState>, parts: Parts, Form(f): Form<ResetForm>| {
                    let st = s2.clone();
                    async move { reset_post(st, state, parts, f).await }
                },
            ),
        )
        .route("/verify-email", get(verify_get))
}

pub(crate) fn authed_routes(st: AuthRouteState) -> Router<AppState> {
    Router::new().route(
        "/resend-verification",
        post(
            move |State(state): State<AppState>, parts: Parts, auth: AuthContext| {
                let st = st.clone();
                async move { resend_post(st, state, parts, auth).await }
            },
        ),
    )
}

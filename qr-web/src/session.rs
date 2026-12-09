//! Sessions: cookie handling, loading, the `AuthContext` extractor, the
//! authentication middleware, and helpers the auth module uses to issue
//! and end sessions.
//!
//! Cookies
//! * `qr_session`  = opaque 256-bit token. Only `hash_token(token)` is
//!   stored (`Session::id_hash`). HttpOnly, SameSite=Lax, Path=/, Secure per
//!   `Config::cookie_secure`.
//! * `qr_remember` = `{tenant_id}.{series_id}.{token}`. Only the hash of
//!   `token` is stored. The stored series carries its own tenant, which is
//!   what scopes the user lookup; the tenant prefix in the cookie is kept
//!   only for compatibility with already-issued cookies and is ignored.
//!   On use the token is rotated; a series presented with the wrong token
//!   is treated as theft and revoked.

use crate::config::Config;
use crate::cookies::*;
use crate::csrf;
use crate::error::WebError;
use crate::state::AppState;
use crate::token::{ct_eq, hash_token, random_token};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Utc};
use qr_core::{
    Error, RememberToken, Result, Role, Session, TenantContext, TenantId, TenantStatus, User,
    UserId,
};

/// Everything a handler needs about the logged-in actor.
#[derive(Debug, Clone)]
pub struct AuthContext {
    /// Pass this to every repository call.
    pub ctx: TenantContext,
    pub session: Session,
    /// The session's CSRF token (for `csrf_input` / `hx-headers`).
    pub csrf_token: String,
    pub username: String,
}

#[axum::async_trait]
impl<S: Send + Sync> FromRequestParts<S> for AuthContext {
    type Rejection = WebError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> std::result::Result<Self, WebError> {
        parts
            .extensions
            .get::<AuthContext>()
            .cloned()
            .ok_or(WebError(Error::Unauthorized))
    }
}

/// Result of trying to authenticate a request.
#[derive(Debug)]
pub struct AuthOutcome {
    pub auth: Option<AuthContext>,
    /// `Set-Cookie` values to add to the response (rotated remember token,
    /// new session after remember-me login, or cleared bad cookies).
    pub set_cookies: Vec<String>,
}

fn secure(cfg: &Config, headers: &HeaderMap) -> bool {
    cfg.cookie_secure || crate::proxy::is_https(headers, cfg.trust_proxy)
}

/// Provisional context used ONLY to fetch the user row by id (qr-core's
/// `UserRepository::get` needs a context, but the role is what we are
/// trying to learn). Lowest privilege on purpose.
fn provisional(tenant_id: TenantId, user: UserId) -> TenantContext {
    TenantContext {
        tenant_id,
        actor: user,
        role: Role::Member,
    }
}

/// Load the user for `(tenant, user_id)` and make sure the tenant is active.
async fn load_actor(
    state: &AppState,
    tenant_id: TenantId,
    user_id: UserId,
) -> Result<Option<User>> {
    let Some(user) = state
        .users
        .get(&provisional(tenant_id, user_id), user_id)
        .await?
    else {
        return Ok(None);
    };
    if user.tenant_id != tenant_id {
        return Ok(None);
    }
    match state.tenants.get(tenant_id).await? {
        Some(t) if t.status == TenantStatus::Active => Ok(Some(user)),
        _ => Ok(None),
    }
}

fn context_for(user: &User, session: Session) -> AuthContext {
    AuthContext {
        ctx: TenantContext {
            tenant_id: user.tenant_id,
            actor: user.id,
            role: user.role,
        },
        csrf_token: session.csrf_token.clone(),
        session,
        username: user.username.clone(),
    }
}

/// Session last_seen is rewritten at most this often.
const TOUCH_INTERVAL_SECS: i64 = 60;

fn parse_remember(v: &str) -> Option<(TenantId, &str, &str)> {
    let mut it = v.splitn(3, '.');
    let tenant: i64 = it.next()?.parse().ok()?;
    let series = it.next().filter(|s| !s.is_empty())?;
    let token = it.next().filter(|s| !s.is_empty())?;
    Some((TenantId(tenant), series, token))
}

/// Resolve the request's identity: session cookie first, then the
/// remember-me cookie. Repository failures are `Err`; "not logged in" is
/// `Ok` with `auth: None`.
pub async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<AuthOutcome> {
    let cfg = &state.config;
    let sec = secure(cfg, headers);
    let now = Utc::now();
    let mut set_cookies = Vec::new();

    if let Some(tok) = get_cookie(headers, SESSION_COOKIE) {
        let h = hash_token(&tok);
        if let Some(s) = state.sessions.get_by_hash(&h, now).await? {
            let idle = Config::chrono(cfg.session_idle_ttl);
            if now - s.last_seen_at <= idle {
                if let Some(user) = load_actor(state, s.tenant_id, s.user_id).await? {
                    if (now - s.last_seen_at).num_seconds() >= TOUCH_INTERVAL_SECS {
                        if let Err(e) = state.sessions.touch(&h, now).await {
                            tracing::warn!(error = %e, "session touch failed");
                        }
                    }
                    return Ok(AuthOutcome {
                        auth: Some(context_for(&user, s)),
                        set_cookies,
                    });
                }
            }
            // idle-expired or user/tenant gone: kill it.
            state.sessions.delete(&h).await?;
        }
        set_cookies.push(clear_cookie(SESSION_COOKIE, sec));
    }

    if let Some(v) = get_cookie(headers, REMEMBER_COOKIE) {
        match remember_login(state, &v, now, sec).await? {
            Some((auth, cookies)) => {
                set_cookies.retain(|c| !c.starts_with(&format!("{SESSION_COOKIE}=")));
                set_cookies.extend(cookies);
                return Ok(AuthOutcome {
                    auth: Some(auth),
                    set_cookies,
                });
            }
            None => set_cookies.push(clear_cookie(REMEMBER_COOKIE, sec)),
        }
    }
    Ok(AuthOutcome {
        auth: None,
        set_cookies,
    })
}

async fn remember_login(
    state: &AppState,
    cookie: &str,
    now: DateTime<Utc>,
    sec: bool,
) -> Result<Option<(AuthContext, Vec<String>)>> {
    let Some((_, series, token)) = parse_remember(cookie) else {
        return Ok(None);
    };
    let Some(rt) = state.remember.get_by_series(series).await? else {
        return Ok(None);
    };
    if rt.expires_at <= now {
        state.remember.revoke(series).await?;
        return Ok(None);
    }
    if !ct_eq(&hash_token(token), &rt.token_hash) {
        // Valid series, wrong token: stolen/replayed cookie. Burn the series.
        tracing::warn!(series, "remember-me token mismatch; revoking series");
        state.remember.revoke(series).await?;
        return Ok(None);
    }
    let Some(user) = load_actor(state, rt.tenant_id, rt.user_id).await? else {
        return Ok(None);
    };
    let cfg = &state.config;
    // Rotate the remember token (sliding expiry) and mint a fresh session.
    let new_token = random_token();
    let remember_exp = now + Config::chrono(cfg.remember_ttl);
    state
        .remember
        .rotate(series, &hash_token(&new_token), remember_exp)
        .await?;
    let (session, session_cookie) = new_session(state, &user, now, sec).await?;
    let cookies = vec![
        session_cookie,
        set_cookie(
            REMEMBER_COOKIE,
            &format!("{}.{}.{}", user.tenant_id.0, series, new_token),
            Some(cfg.remember_ttl.as_secs() as i64),
            sec,
        ),
    ];
    Ok(Some((context_for(&user, session), cookies)))
}

async fn new_session(
    state: &AppState,
    user: &User,
    now: DateTime<Utc>,
    sec: bool,
) -> Result<(Session, String)> {
    let cfg = &state.config;
    let token = random_token();
    let session = Session {
        id_hash: hash_token(&token),
        user_id: user.id,
        tenant_id: user.tenant_id,
        csrf_token: random_token(),
        created_at: now,
        last_seen_at: now,
        expires_at: now + Config::chrono(cfg.session_ttl),
    };
    state.sessions.create(&session).await?;
    // Browser-session cookie lifetime = absolute server expiry.
    let cookie = set_cookie(
        SESSION_COOKIE,
        &token,
        Some(cfg.session_ttl.as_secs() as i64),
        sec,
    );
    Ok((session, cookie))
}

/// Log `user` in: ALWAYS a brand-new session id (session-fixation fix);
/// any session named by the request's old cookie is deleted. With
/// `remember`, also issues a remember-me series. Returns the `Set-Cookie`
/// values to put on the response.
pub async fn start_session(
    state: &AppState,
    request_headers: &HeaderMap,
    user: &User,
    remember: bool,
) -> Result<Vec<String>> {
    let sec = secure(&state.config, request_headers);
    let now = Utc::now();
    if let Some(old) = get_cookie(request_headers, SESSION_COOKIE) {
        state.sessions.delete(&hash_token(&old)).await?;
    }
    let (_, session_cookie) = new_session(state, user, now, sec).await?;
    let mut cookies = vec![session_cookie];
    if remember {
        let token = random_token();
        let series = random_token();
        let exp = now + Config::chrono(state.config.remember_ttl);
        state
            .remember
            .issue(&RememberToken {
                series_id: series.clone(),
                tenant_id: user.tenant_id,
                user_id: user.id,
                token_hash: hash_token(&token),
                expires_at: exp,
            })
            .await?;
        cookies.push(set_cookie(
            REMEMBER_COOKIE,
            &format!("{}.{}.{}", user.tenant_id.0, series, token),
            Some(state.config.remember_ttl.as_secs() as i64),
            sec,
        ));
    } else if let Some(v) = get_cookie(request_headers, REMEMBER_COOKIE) {
        // Logging in without "remember me" retires a stale series.
        if let Some((_, series, _)) = parse_remember(&v) {
            state.remember.revoke(series).await?;
        }
        cookies.push(clear_cookie(REMEMBER_COOKIE, sec));
    }
    Ok(cookies)
}

/// Log out: delete the server-side session and remember-me series named by
/// the request cookies. Returns the clearing `Set-Cookie` values.
pub async fn end_session(state: &AppState, request_headers: &HeaderMap) -> Result<Vec<String>> {
    let sec = secure(&state.config, request_headers);
    if let Some(tok) = get_cookie(request_headers, SESSION_COOKIE) {
        state.sessions.delete(&hash_token(&tok)).await?;
    }
    if let Some(v) = get_cookie(request_headers, REMEMBER_COOKIE) {
        if let Some((_, series, _)) = parse_remember(&v) {
            state.remember.revoke(series).await?;
        }
    }
    Ok(vec![
        clear_cookie(SESSION_COOKIE, sec),
        clear_cookie(REMEMBER_COOKIE, sec),
    ])
}

fn unauthenticated(req_headers: &HeaderMap) -> Response {
    if req_headers.contains_key("hx-request") {
        // HTMX: a 3xx would be followed inside the XHR and swapped into the
        // page. Tell it to do a full navigation instead.
        let mut r = StatusCode::UNAUTHORIZED.into_response();
        r.headers_mut()
            .insert("hx-redirect", HeaderValue::from_static("/login"));
        return r;
    }
    Redirect::to("/login").into_response()
}

/// The authenticated-stack middleware (applied by `compose::build`):
/// session-load -> TenantContext -> CSRF. On failure it RETURNS the
/// redirect/403 itself; `next` (the handler) is never called, so no
/// protected body can leak (the PHP no-`exit` bug).
pub async fn auth_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let outcome = match authenticate(&state, req.headers()).await {
        Ok(o) => o,
        Err(e) => return WebError(e).into_response(),
    };
    let Some(auth) = outcome.auth else {
        let mut resp = unauthenticated(req.headers());
        append_set_cookies(resp.headers_mut(), &outcome.set_cookies);
        return resp;
    };
    let req = if csrf::is_mutating(req.method()) {
        match csrf::enforce(req, &auth.csrf_token).await {
            Ok(r) => r,
            Err(e) => {
                let mut resp = e.into_response();
                append_set_cookies(resp.headers_mut(), &outcome.set_cookies);
                return resp;
            }
        }
    } else {
        req
    };
    let mut req = req;
    req.extensions_mut().insert(auth);
    let mut resp = next.run(req).await;
    append_set_cookies(resp.headers_mut(), &outcome.set_cookies);
    resp.headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    resp
}

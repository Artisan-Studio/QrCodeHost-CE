//! # qr-mod-users
//!
//! User management for the single-tenant CE (port of `users.php`,
//! `user.php`, `forms/table_users.php`, `forms/form_users.php`). Every
//! route is **Super only**: enforced in each handler via `ctx.role` (a
//! Member/Admin gets 403) and, cosmetically, by the nav entry's
//! `required_role`.
//!
//! | Method | Path           | Notes                                                      |
//! |--------|----------------|------------------------------------------------------------|
//! | GET    | `/users`       | list; `search`, `sort` (`id`\|`username`), `dir`, `page`   |
//! | GET    | `/user`        | add form; `?edit=true&id=N` edit form                      |
//! | POST   | `/user`        | create, or update when hidden `edit=true` + `id` present   |
//! | POST   | `/user/delete` | field `del_id`; cannot delete yourself                     |
//!
//! All POSTs carry the CSRF token (checked by the composer's middleware).
//! Changing a user's password or role, and deleting a user, revokes all of
//! that user's sessions and remember-me tokens.

mod validate;

use axum::extract::{Form, RawQuery, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use maud::{html, Markup};
use qr_core::{
    Error, NewUser, Pagination, Role, SortDir, User, UserId, UserListQuery, UserPatch, UserSortBy,
};
use qr_web::{
    confirm_delete_modal, delete_button, hash_password, pagination_links, redirect_with_flash,
    AppState, AuthContext, FlashMessage, Module, NavEntry, PageContext, WebError, WebResult,
};
use serde::Deserialize;
use std::collections::HashMap;

const PER_PAGE: u32 = 15;
const MODAL_ID: &str = "delete-modal";

#[derive(Default)]
pub struct UsersModule;

impl Module for UsersModule {
    fn name(&self) -> &'static str {
        "users"
    }

    fn routes(&self) -> Router<AppState> {
        Router::new()
            .route("/users", get(list))
            .route("/user", get(form).post(save))
            .route("/user/delete", post(delete))
    }

    fn nav(&self) -> Vec<NavEntry> {
        vec![NavEntry::new("Users", "/users")
            .icon("fa-users")
            .order(90)
            .required_role(Role::Super)]
    }
}

fn require_super(auth: &AuthContext) -> WebResult<()> {
    if auth.ctx.role == Role::Super {
        Ok(())
    } else {
        Err(WebError(Error::Forbidden))
    }
}

fn parse_query(raw: Option<&str>) -> HashMap<String, String> {
    form_urlencoded::parse(raw.unwrap_or("").as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn parse_id(s: Option<&str>) -> Option<UserId> {
    s.and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|i| *i > 0)
        .map(UserId)
}

/// Allow-listed sort parsing with safe fallbacks (id ascending).
fn parse_sort(q: &HashMap<String, String>) -> (UserSortBy, SortDir) {
    let by = match q.get("sort").map(String::as_str) {
        Some("username") => UserSortBy::Username,
        _ => UserSortBy::Id,
    };
    let dir = match q.get("dir").map(String::as_str) {
        Some("desc") => SortDir::Desc,
        _ => SortDir::Asc,
    };
    (by, dir)
}

fn sort_href(search: &str, sort: &str, dir: &str) -> String {
    let mut s = form_urlencoded::Serializer::new(String::new());
    if !search.is_empty() {
        s.append_pair("search", search);
    }
    s.append_pair("sort", sort).append_pair("dir", dir);
    format!("/users?{}", s.finish())
}

async fn list(
    page: PageContext,
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
) -> WebResult<Markup> {
    require_super(&page.auth)?;
    let q = parse_query(raw.as_deref());
    let search = q
        .get("search")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let search: String = search.chars().take(100).collect();
    let (sort_by, sort_dir) = parse_sort(&q);
    let page_no = q
        .get("page")
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 1_000_000);
    let result = state
        .users
        .list(
            &page.auth.ctx,
            &UserListQuery {
                search: (!search.is_empty()).then(|| search.clone()),
                sort_by,
                sort_dir,
                page: Pagination {
                    page: page_no,
                    per_page: PER_PAGE,
                },
            },
        )
        .await?;

    let (cur_sort, cur_dir) = (
        if sort_by == UserSortBy::Username {
            "username"
        } else {
            "id"
        },
        if sort_dir == SortDir::Desc {
            "desc"
        } else {
            "asc"
        },
    );
    let next_dir = |col: &str| {
        if col == cur_sort && cur_dir == "asc" {
            "desc"
        } else {
            "asc"
        }
    };
    let arrow = |col: &str| -> &'static str {
        match (col == cur_sort, cur_dir) {
            (true, "asc") => " \u{25B2}",
            (true, _) => " \u{25BC}",
            _ => "",
        }
    };
    let me = page.auth.ctx.actor;

    let actions = html! {
        a href="/user" class="btn btn-success" { i class="fa fa-plus" {} " Add new" }
    };
    let content = html! {
        form method="get" action="/users" class="mb-3" {
            input type="hidden" name="sort" value=(cur_sort);
            input type="hidden" name="dir" value=(cur_dir);
            div class="input-group" {
                input type="search" name="search" class="form-control" placeholder="Search username or email" value=(search) maxlength="100";
                div class="input-group-append" {
                    button type="submit" class="btn btn-default" { i class="fas fa-search" {} }
                }
            }
        }
        div class="row" { div class="col-12" { div class="card" {
            div class="card-body table-responsive p-0" {
                table class="table table-striped table-bordered" {
                    thead { tr {
                        th width="5%" { a href=(sort_href(&search, "id", next_dir("id"))) { "ID" (arrow("id")) } }
                        th width="30%" { a href=(sort_href(&search, "username", next_dir("username"))) { "Username" (arrow("username")) } }
                        th width="30%" { "Email" }
                        th width="25%" { "Role" }
                        th width="10%" { "Actions" }
                    } }
                    tbody {
                        @for u in &result.items {
                            tr {
                                td { (u.id) }
                                td { (u.username) }
                                td { (u.email.as_deref().unwrap_or("")) }
                                td { (validate::role_label(u.role)) }
                                td {
                                    a href={"/user?edit=true&id=" (u.id)} class="btn btn-primary" { i class="fas fa-edit" {} }
                                    " "
                                    @if u.id != me {
                                        (delete_button(MODAL_ID, &u.id.to_string()))
                                    }
                                }
                            }
                        }
                        @if result.items.is_empty() {
                            tr { td colspan="5" class="text-center text-muted" { "No users found" } }
                        }
                    }
                }
            }
            div class="card-footer clearfix" {
                (pagination_links(result.page, result.total_pages, "/users", raw.as_deref()))
            }
        } } }
        (confirm_delete_modal(MODAL_ID, "/user/delete", "del_id", &page.auth.csrf_token,
            "Are you sure you want to delete this user? Their sessions will be revoked."))
    };
    Ok(page.render_with_actions("Users", actions, content))
}

async fn form(
    page: PageContext,
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
) -> WebResult<Markup> {
    require_super(&page.auth)?;
    let q = parse_query(raw.as_deref());
    let editing = q.get("edit").map(String::as_str) == Some("true") && q.contains_key("id");
    let existing: Option<User> = if editing {
        let id = parse_id(q.get("id").map(String::as_str)).ok_or(WebError(Error::NotFound))?;
        Some(
            state
                .users
                .get(&page.auth.ctx, id)
                .await?
                .ok_or(WebError(Error::NotFound))?,
        )
    } else {
        None
    };
    let role = existing.as_ref().map(|u| u.role).unwrap_or(Role::Member);
    let title = if editing { "Update User" } else { "Add User" };
    let content = html! {
        div class="card card-primary" {
            div class="card-header" { h3 class="card-title" { "Enter the requested data" } }
            form class="well form-horizontal" action="/user" method="post" autocomplete="off" {
                (page.csrf_input())
                div class="card-body" { fieldset {
                    div class="col-sm-4" { div class="form-group" {
                        label for="username" { "Username *" }
                        div class="input-group" {
                            div class="input-group-prepend" { span class="input-group-text" { i class="fa fa-user" {} } }
                            input type="text" id="username" name="username" placeholder="Username" class="form-control"
                                required maxlength="64" autocomplete="off"
                                value=(existing.as_ref().map(|u| u.username.as_str()).unwrap_or(""));
                        }
                        small class="text-muted" { "Letters, digits, '.', '_' and '-'. Used to log in." }
                    } }
                    div class="col-sm-4" { div class="form-group" {
                        label for="email" { "Email" }
                        div class="input-group" {
                            div class="input-group-prepend" { span class="input-group-text" { i class="fa fa-envelope" {} } }
                            input type="email" id="email" name="email" placeholder="Email (optional)" class="form-control"
                                maxlength="254" autocomplete="off"
                                value=(existing.as_ref().and_then(|u| u.email.as_deref()).unwrap_or(""));
                        }
                        small class="text-muted" { "Optional. Can also be used to log in." }
                    } }
                    div class="col-sm-4" { div class="form-group" {
                        label for="password" { "Password" @if !editing { " *" } }
                        div class="input-group" {
                            div class="input-group-prepend" { span class="input-group-text" { i class="fa fa-lock" {} } }
                            input type="password" id="password" name="password" class="form-control"
                                required[!editing] minlength="8" maxlength="1024" autocomplete="new-password"
                                placeholder=(if editing { "Leave blank to keep the current password" } else { "At least 8 characters" });
                        }
                    } }
                    div class="col-sm-4" {
                        label { "Role *" }
                        div class="form-group" {
                            @for r in [Role::Super, Role::Admin, Role::Member] {
                                div class="radio" { label class="radio" {
                                    input type="radio" name="role" value=(validate::role_value(r)) required checked[role == r];
                                    " " (validate::role_label(r))
                                } }
                            }
                        }
                    }
                    @if let Some(u) = &existing {
                        input type="hidden" name="id" value=(u.id);
                        input type="hidden" name="edit" value="true";
                    }
                } }
                div class="card-footer" { button type="submit" class="btn btn-primary" { "Submit" } }
            }
        }
    };
    Ok(page.render(title, content))
}

#[derive(Deserialize, Default)]
struct UserForm {
    #[serde(default)]
    username: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    edit: String,
}

fn failure(to: &str, msg: impl Into<String>) -> Response {
    redirect_with_flash(to, FlashMessage::failure(msg))
}

/// Friendly text for uniqueness conflicts (the backend's message is a raw
/// driver string).
fn conflict_msg() -> &'static str {
    "That username or email is already in use"
}

async fn revoke_sessions(state: &AppState, id: UserId) -> qr_core::Result<()> {
    state.sessions.delete_all_for_user(id).await?;
    state.remember.revoke_all_for_user(id).await
}

async fn save(
    State(state): State<AppState>,
    auth: AuthContext,
    Form(f): Form<UserForm>,
) -> WebResult<Response> {
    require_super(&auth)?;
    if f.edit == "true" {
        update_user(&state, &auth, f).await
    } else {
        create_user(&state, &auth, f).await
    }
}

async fn create_user(state: &AppState, auth: &AuthContext, f: UserForm) -> WebResult<Response> {
    let back = "/user";
    let parsed = (|| -> Result<NewUser, String> {
        let username = validate::username(&f.username)?;
        let email = validate::email(&f.email)?;
        validate::password(&f.password)?;
        let role = validate::role(&f.role)?;
        let password_hash = hash_password(&f.password).map_err(|e| {
            tracing::error!(error = %e, "password hashing failed");
            "Could not hash the password".to_owned()
        })?;
        Ok(NewUser {
            username,
            email,
            password_hash,
            role,
        })
    })();
    let new = match parsed {
        Ok(n) => n,
        Err(m) => return Ok(failure(back, m)),
    };
    match state.users.create(&auth.ctx, new).await {
        Ok(u) => {
            tracing::info!(actor = %auth.ctx.actor, user = %u.id, "user created");
            Ok(redirect_with_flash(
                "/users",
                FlashMessage::success("User added successfully"),
            ))
        }
        Err(Error::Conflict(_)) => Ok(failure(back, conflict_msg())),
        Err(Error::Invalid(m)) => Ok(failure(back, m)),
        Err(e) => Err(e.into()),
    }
}

async fn update_user(state: &AppState, auth: &AuthContext, f: UserForm) -> WebResult<Response> {
    let id = parse_id(Some(&f.id)).ok_or(WebError(Error::NotFound))?;
    let target = state
        .users
        .get(&auth.ctx, id)
        .await?
        .ok_or(WebError(Error::NotFound))?;
    let back = format!("/user?edit=true&id={id}");

    let parsed = (|| -> Result<(String, Option<String>, Role, Option<String>), String> {
        let username = validate::username(&f.username)?;
        let email = validate::email(&f.email)?;
        let role = validate::role(&f.role)?;
        let hash = if f.password.is_empty() {
            None
        } else {
            validate::password(&f.password)?;
            Some(hash_password(&f.password).map_err(|e| {
                tracing::error!(error = %e, "password hashing failed");
                "Could not hash the password".to_owned()
            })?)
        };
        Ok((username, email, role, hash))
    })();
    let (username, email, role, hash) = match parsed {
        Ok(p) => p,
        Err(m) => return Ok(failure(&back, m)),
    };

    // Never allow the tenant to end up without a Super user.
    if target.role == Role::Super && role != Role::Super {
        let supers = state
            .users
            .list_all(&auth.ctx)
            .await?
            .iter()
            .filter(|u| u.role == Role::Super)
            .count();
        if supers <= 1 {
            return Ok(failure(&back, "Cannot demote the last super admin"));
        }
    }

    let revoke = hash.is_some() || role != target.role;
    let patch = UserPatch {
        username: Some(username),
        email: Some(email),
        password_hash: hash,
        role: Some(role),
    };
    match state.users.update(&auth.ctx, id, patch).await {
        Ok(_) => {}
        Err(Error::Conflict(_)) => return Ok(failure(&back, conflict_msg())),
        Err(Error::Invalid(m)) => return Ok(failure(&back, m)),
        Err(e) => return Err(e.into()),
    }
    if revoke {
        revoke_sessions(state, id).await?;
        tracing::info!(actor = %auth.ctx.actor, user = %id, "user sessions revoked after credential/role change");
        if id == auth.ctx.actor {
            return Ok(redirect_with_flash(
                "/login",
                FlashMessage::info("Your credentials or role changed. Please log in again."),
            ));
        }
    }
    Ok(redirect_with_flash(
        "/users",
        FlashMessage::success("User updated successfully!"),
    ))
}

#[derive(Deserialize)]
struct DeleteForm {
    #[serde(default)]
    del_id: String,
}

async fn delete(
    State(state): State<AppState>,
    auth: AuthContext,
    Form(f): Form<DeleteForm>,
) -> WebResult<Response> {
    require_super(&auth)?;
    let id = parse_id(Some(&f.del_id)).ok_or(WebError(Error::NotFound))?;
    if id == auth.ctx.actor {
        return Ok(failure("/users", "You cannot delete your own account"));
    }
    if state.users.get(&auth.ctx, id).await?.is_none() {
        return Ok(failure("/users", "Unable to delete user: not found"));
    }
    revoke_sessions(&state, id).await?;
    state.users.delete(&auth.ctx, id).await?;
    tracing::info!(actor = %auth.ctx.actor, user = %id, "user deleted");
    Ok(redirect_with_flash(
        "/users",
        FlashMessage::info("User deleted successfully!"),
    ))
}

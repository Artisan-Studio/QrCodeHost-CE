//! Login page (port of the PHP `login.php` AdminLTE login box).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{html, Markup};
use qr_web::flash::{FlashKind, FlashMessage};
use qr_web::{bare_page, Config};

fn login_markup(config: &Config, flashes: &[FlashMessage], forgot_link: bool) -> Markup {
    let body = html! {
        div class="login-box" {
            div class="login-logo" {
                img src="/dist/img/DynamicQRCode_Original.png" alt=(config.app_name) style="width: 95%; height: 95%";
            }
            div class="card" {
                div class="card-body login-card-body" {
                    p class="login-box-msg" { "Sign in to start your session" }
                    form method="post" action="/login" {
                        div class="input-group mb-3" {
                            input type="text" name="username" class="form-control"
                                placeholder="Username or email" required autocomplete="username" autofocus;
                            div class="input-group-append" {
                                div class="input-group-text" { span class="fa fa-user" {} }
                            }
                        }
                        div class="input-group mb-3" {
                            input type="password" name="password" class="form-control"
                                placeholder="Password" required autocomplete="current-password";
                            div class="input-group-append" {
                                div class="input-group-text" { span class="fas fa-lock" {} }
                            }
                        }
                        div class="row" {
                            div class="col-8" {
                                div class="icheck-primary" {
                                    input name="remember" type="checkbox" id="remember";
                                    label for="remember" { "Remember Me" }
                                }
                            }
                            div class="col-4" {
                                button type="submit" class="btn btn-primary btn-block" { "Sign In" }
                            }
                        }
                    }
                    @if forgot_link {
                        p class="mb-1 mt-3" { a href="/forgot-password" { "I forgot my password" } }
                    }
                    @for m in flashes {
                        br;
                        div class="text-center mb-3" {
                            div class="card-body p-0" {
                                div class={"alert alert-dismissable " @match m.kind {
                                    FlashKind::Failure => "alert-danger",
                                    FlashKind::Success => "alert-success",
                                    FlashKind::Info => "alert-info",
                                }} role="alert" {
                                    button type="button" class="close" data-dismiss="alert" aria-hidden="true" { "×" }
                                    (m.text)
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    bare_page(config, "Login", "login-page", body)
}

pub fn login_page(config: &Config, flashes: &[FlashMessage], forgot_link: bool) -> Markup {
    login_markup(config, flashes, forgot_link)
}

pub fn login_page_status(
    config: &Config,
    flashes: &[FlashMessage],
    forgot_link: bool,
    status: StatusCode,
) -> Response {
    (status, login_markup(config, flashes, forgot_link)).into_response()
}

fn box_page(config: &Config, title: &str, msg: &str, content: Markup) -> Markup {
    let body = html! {
        div class="login-box" {
            div class="card" {
                div class="card-body login-card-body" {
                    p class="login-box-msg" { (msg) }
                    (content)
                }
            }
        }
    };
    bare_page(config, title, "login-page", body)
}

/// A message-only page with a link back to sign in.
pub fn notice_page(config: &Config, title: &str, msg: &str) -> Markup {
    box_page(
        config,
        title,
        msg,
        html! { p class="mb-0 text-center" { a href="/login" { "Back to sign in" } } },
    )
}

pub fn forgot_form(config: &Config) -> Markup {
    box_page(
        config,
        "Forgot password",
        "Enter your email address and we will send you a link to reset your password.",
        html! {
            form method="post" action="/forgot-password" {
                div class="input-group mb-3" {
                    input type="email" name="email" class="form-control" placeholder="Email"
                        required autocomplete="email" maxlength="255" autofocus;
                    div class="input-group-append" {
                        div class="input-group-text" { span class="fas fa-envelope" {} }
                    }
                }
                button type="submit" class="btn btn-primary btn-block" { "Send reset link" }
            }
            p class="mt-3 mb-0" { a href="/login" { "Back to sign in" } }
        },
    )
}

pub fn reset_form(config: &Config, token: &str, error: Option<&str>) -> Markup {
    box_page(
        config,
        "Reset password",
        "Choose a new password.",
        html! {
            @if let Some(e) = error {
                div class="alert alert-danger" role="alert" { (e) }
            }
            form method="post" action="/reset-password" {
                input type="hidden" name="token" value=(token);
                div class="input-group mb-3" {
                    input type="password" name="password" class="form-control"
                        placeholder="New password" required autocomplete="new-password" autofocus;
                    div class="input-group-append" {
                        div class="input-group-text" { span class="fas fa-lock" {} }
                    }
                }
                div class="input-group mb-3" {
                    input type="password" name="confirm" class="form-control"
                        placeholder="Confirm new password" required autocomplete="new-password";
                    div class="input-group-append" {
                        div class="input-group-text" { span class="fas fa-lock" {} }
                    }
                }
                button type="submit" class="btn btn-primary btn-block" { "Change password" }
            }
        },
    )
}

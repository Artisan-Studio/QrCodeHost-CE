//! Login page (port of the PHP `login.php` AdminLTE login box).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{html, Markup};
use qr_web::flash::{FlashKind, FlashMessage};
use qr_web::{bare_page, Config};

fn login_markup(config: &Config, flashes: &[FlashMessage]) -> Markup {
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

pub fn login_page(config: &Config, flashes: &[FlashMessage]) -> Markup {
    login_markup(config, flashes)
}

pub fn login_page_status(
    config: &Config,
    flashes: &[FlashMessage],
    status: StatusCode,
) -> Response {
    (status, login_markup(config, flashes)).into_response()
}

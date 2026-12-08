//! `WebError`: the one mapping from `qr_core::Error` to HTTP, shared by
//! every handler.
//!
//! | qr_core::Error | HTTP                                         |
//! |----------------|----------------------------------------------|
//! | NotFound       | 404                                          |
//! | Invalid(msg)   | 422 (message shown)                          |
//! | Conflict(msg)  | 409 (message shown)                          |
//! | Unauthorized   | 303 redirect to `/login`                     |
//! | Forbidden      | 403                                          |
//! | Storage(msg)   | 500, `msg` is LOGGED only, never rendered    |

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{html, Markup, DOCTYPE};
use qr_core::Error;

#[derive(Debug)]
pub struct WebError(pub Error);

pub type WebResult<T> = Result<T, WebError>;

impl From<Error> for WebError {
    fn from(e: Error) -> Self {
        WebError(e)
    }
}

impl WebError {
    /// 403 for a missing/invalid CSRF token.
    pub fn csrf() -> Self {
        WebError(Error::Forbidden)
    }

    /// The HTTP status this error maps to (`Unauthorized` reports 401 even
    /// though the response is a redirect).
    pub fn status(&self) -> StatusCode {
        match &self.0 {
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Error::Conflict(_) => StatusCode::CONFLICT,
            Error::Unauthorized => StatusCode::UNAUTHORIZED,
            Error::Forbidden => StatusCode::FORBIDDEN,
            Error::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

fn error_page(status: StatusCode, message: &str) -> Markup {
    let title = status.canonical_reason().unwrap_or("Error");
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (status.as_u16()) " " (title) }
                link rel="stylesheet" href="/dist/css/adminlte.min.css";
            }
            body class="hold-transition" {
                div class="container pt-5" {
                    div class="error-page" {
                        h2 class="headline text-danger" { (status.as_u16()) }
                        div class="error-content" {
                            h3 { (title) }
                            p { (message) }
                            p { a href="/" { "Return to the dashboard" } }
                        }
                    }
                }
            }
        }
    }
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        let status = self.status();
        let message = match &self.0 {
            Error::Unauthorized => return Redirect::to("/login").into_response(),
            Error::NotFound => "The requested page or record was not found.".to_owned(),
            Error::Invalid(m) | Error::Conflict(m) => m.clone(),
            Error::Forbidden => "You are not allowed to do that.".to_owned(),
            Error::Storage(detail) => {
                // Detail goes to the log only.
                tracing::error!(error = %detail, "storage error while handling request");
                "Something went wrong on our side. Please try again.".to_owned()
            }
        };
        let mut resp = (status, error_page(status, &message)).into_response();
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn body_of(r: Response) -> String {
        String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn maps_each_variant() {
        let cases = [
            (Error::NotFound, 404),
            (Error::Invalid("bad".into()), 422),
            (Error::Conflict("dup".into()), 409),
            (Error::Forbidden, 403),
            (Error::Storage("db down".into()), 500),
        ];
        for (e, code) in cases {
            let r = WebError(e).into_response();
            assert_eq!(r.status().as_u16(), code);
        }
        let r = WebError(Error::Unauthorized).into_response();
        assert!(r.status().is_redirection());
        assert_eq!(r.headers()[header::LOCATION], "/login");
    }

    #[tokio::test]
    async fn storage_detail_not_shown_but_invalid_message_escaped() {
        let b =
            body_of(WebError(Error::Storage("secret dsn=postgres://u:p@h".into())).into_response())
                .await;
        assert!(!b.contains("secret") && !b.contains("postgres"));
        let b =
            body_of(WebError(Error::Invalid("<script>x</script>".into())).into_response()).await;
        assert!(b.contains("&lt;script&gt;") && !b.contains("<script>x"));
    }
}

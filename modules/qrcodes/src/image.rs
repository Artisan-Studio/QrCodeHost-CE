//! `GET /qrcodes/:id/image` — authenticated; tenant + ownership visibility
//! come from `QrcodeRepository::get` (None => 404). The image is rendered
//! from the stored row and cached under a content hash; nothing here ever
//! touches a path built from user input.

use crate::common::*;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use qr_core::{Error, ImageFormat, Qrcode};
use qr_web::{AppState, AuthContext, WebResult};
use std::collections::HashMap;

pub(crate) async fn image(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> WebResult<Response> {
    let ctx = &auth.ctx;
    let code = state
        .qrcodes
        .get(ctx, qr_core::QrcodeId(id))
        .await?
        .ok_or(Error::NotFound)?;
    let payload = payload_of(&state, ctx, &code).await?;
    let bytes = render_cached(&state, ctx, &payload, &code.render).await?;
    let download = q.get("download").map(|v| v == "1").unwrap_or(false);
    Ok(image_response(&code, bytes, download))
}

pub(crate) fn content_type(f: ImageFormat) -> &'static str {
    match f {
        ImageFormat::Png => "image/png",
        ImageFormat::Svg => "image/svg+xml",
    }
}

fn image_response(code: &Qrcode, bytes: Vec<u8>, download: bool) -> Response {
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(code.render.format)),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    if code.render.format == ImageFormat::Svg {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
        );
    }
    if download {
        let name = format!(
            "{}.{}",
            sanitize_filename(&code.label),
            ext(code.render.format)
        );
        // The name is [A-Za-z0-9._-] only, so this cannot fail or inject.
        if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
    }
    resp
}

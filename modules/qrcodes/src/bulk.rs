//! `POST /qrcodes/bulk` — bulk delete / zip download. Replaces
//! `bulk_action.php`: authenticated, CSRF-protected (composer), `type` is a
//! closed enum, every id goes through the tenant/ownership-checked
//! repository, and the zip is built from rendered (cached) images — never
//! from stored file names.

use crate::common::*;
use crate::dynamic::kind_of;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use qr_core::{Error, KindFilter, QrcodeId};
use qr_web::{redirect_with_flash, AppState, AuthContext, FlashMessage, WebResult};
use std::io::{Cursor, Write};

pub(crate) async fn bulk(
    State(state): State<AppState>,
    auth: AuthContext,
    body: Bytes,
) -> WebResult<Response> {
    let mut action = String::new();
    let mut ty = String::new();
    let mut ids: Vec<i64> = Vec::new();
    for (k, v) in form_urlencoded::parse(&body) {
        match k.as_ref() {
            "action" => action = v.into_owned(),
            "type" => ty = v.into_owned(),
            "id" | "id[]" | "action[]" => {
                ids.push(
                    v.trim()
                        .parse()
                        .map_err(|_| Error::Invalid("Invalid selection".into()))?,
                );
            }
            _ => {}
        }
    }
    let kind = match ty.as_str() {
        "dynamic" => KindFilter::Dynamic,
        "static" => KindFilter::Static,
        _ => return Err(Error::Invalid("Type not allowed".into()).into()),
    };
    let back = if kind == KindFilter::Dynamic {
        "/dynamic_qrcodes"
    } else {
        "/static_qrcodes"
    };
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(redirect_with_flash(
            back,
            FlashMessage::failure("No qrcodes were selected."),
        ));
    }
    if ids.len() > MAX_BULK {
        return Err(Error::Invalid(format!("Select at most {MAX_BULK} Qr codes at once")).into());
    }

    // Load every selected code first, through the tenant/ownership-checked
    // repository; anything not visible (or of the wrong kind) aborts the
    // whole request before any side effect.
    let ctx = &auth.ctx;
    let mut codes = Vec::with_capacity(ids.len());
    for id in &ids {
        let c = state
            .qrcodes
            .get(ctx, QrcodeId(*id))
            .await?
            .ok_or(Error::NotFound)?;
        if kind_of(&c) != kind {
            return Err(Error::NotFound.into());
        }
        codes.push(c);
    }

    match action.as_str() {
        "delete" => {
            for c in &codes {
                if let Err(Error::Invalid(m)) = check_can_delete(ctx, c.owner_user_id) {
                    return Ok(redirect_with_flash(back, FlashMessage::failure(m)));
                }
            }
            for c in &codes {
                state.qrcodes.delete(ctx, c.id).await?;
                purge_artifact(&state, ctx, c).await;
            }
            Ok(redirect_with_flash(
                back,
                FlashMessage::success(format!("{} Qr code(s) deleted", codes.len())),
            ))
        }
        "download" => {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for c in &codes {
                let payload = payload_of(&state, ctx, c).await?;
                let bytes = render_cached(&state, ctx, &payload, &c.render).await?;
                // Name = sanitized label + db id: unique and ASCII-safe.
                let name = format!(
                    "{}-{}.{}",
                    sanitize_filename(&c.label),
                    c.id,
                    ext(c.render.format)
                );
                zip.start_file(name, opts)
                    .map_err(|e| Error::Storage(format!("zip: {e}")))?;
                zip.write_all(&bytes)
                    .map_err(|e| Error::Storage(format!("zip: {e}")))?;
            }
            let out = zip
                .finish()
                .map_err(|e| Error::Storage(format!("zip: {e}")))?
                .into_inner();
            let mut resp = (StatusCode::OK, out).into_response();
            let h = resp.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            );
            h.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"qrcodes.zip\""),
            );
            h.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            Ok(resp)
        }
        _ => Err(Error::Invalid("Action not allowed".into()).into()),
    }
}

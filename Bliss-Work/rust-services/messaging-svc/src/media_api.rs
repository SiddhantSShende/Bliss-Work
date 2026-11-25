//! HTTP surface of attachments and media: `POST /api/v1/attachments` (multipart upload), `POST /attachments/{id}/commit`,
//! `POST /attachments/links` (signed download URLs), the SIGNED `GET /media/{id}` (no JWT: a browser cannot put an
//! `Authorization` header on `<img src>`; the HMAC grant authenticates and the handler re-checks scope membership as the
//! granted user on every hit, and the org's suspension), `GET /internal/mail/{mailId}/attachments/{id}` (file bytes for
//! email-worker) and `DELETE /mail/drafts/{id}/attachments/{attachmentId}`.
//!
//! Previews live in `preview.rs` and the map proxy in `maps.rs`. NOT ported: `GET /recordings/{id}` (call recordings).
//!
//! DIFFERENCE: the upload body is buffered in memory (capped at `MEDIA_MAX_BYTES` + 64 KiB multipart framing) where Go streams
//! to a temp file; `Last-Modified` / `If-Modified-Since` are not emitted (ETag/`If-None-Match` and single-range `Range` are).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::apierror::{ApiError, StoreError, map_store_error};
use crate::app::AppState;
use crate::auth::Claims;
use crate::gojson::{decode_struct, empty_response, json_response, null_as_empty};
use crate::http::{internal_ok, parse_query, query_get, split, valid_uuid};
use crate::media::{
    BlobError, Grant, KIND_ATTACHMENT, MULTIPART_OVERHEAD, parse_multipart, sanitize_filename,
    serve_headers, sniff,
};
use crate::middleware::read_capped;
use crate::store::attachments::{
    MAX_LINK_BATCH, NewAttachment, ROLE_FILE, ROLE_THUMB, valid_attachment_scope,
};
use crate::{reqctx, slog};

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

fn query_int(query: &[(String, String)], key: &str) -> Option<i32> {
    let raw = query_get(query, key);
    if raw.is_empty() {
        return None;
    }
    match raw.parse::<i64>() {
        Ok(value) if (0..=(1 << 30)).contains(&value) => Some(value as i32),
        _ => None,
    }
}

fn too_large() -> ApiError {
    ApiError::with_code(
        413,
        "payload_too_large",
        "file exceeds the maximum upload size",
    )
}

/// `POST /api/v1/attachments`.
pub async fn upload_attachment(State(state): State<AppState>, request: Request<Body>) -> Response {
    let Some(claims) = request.extensions().get::<Claims>().cloned() else {
        return ApiError::unauthorized("missing auth context").into_response();
    };
    let (parts, body) = request.into_parts();
    let query = parts.uri.query().map(parse_query).unwrap_or_default();
    let (Some(org), Some(user)) = (valid_uuid(&claims.org_id), valid_uuid(&claims.user_id)) else {
        return ApiError::internal().into_response();
    };
    let scope = query_get(&query, "scope").to_owned();
    let Some(scope_id) =
        valid_uuid(query_get(&query, "scopeId")).filter(|_| valid_attachment_scope(&scope))
    else {
        return ApiError::bad_request("scope and scopeId are required").into_response();
    };
    let role = match query_get(&query, "role") {
        "" => ROLE_FILE.to_owned(),
        other => other.to_owned(),
    };
    if role != ROLE_FILE && role != ROLE_THUMB {
        return ApiError::bad_request("invalid role").into_response();
    }
    let parent = match query_get(&query, "parentId") {
        "" => None,
        text => match valid_uuid(text) {
            Some(id) => Some(id),
            None => return ApiError::bad_request("invalid parentId").into_response(),
        },
    };
    if let Err(error) = state
        .store
        .authorize_attachment_scope(org, user, &scope, scope_id)
        .await
    {
        return map_store_error(&error).into_response();
    }
    if state.media_org_daily_bytes > 0 {
        match state.store.org_media_bytes_last_24h(org).await {
            Err(error) => return map_store_error(&error).into_response(),
            Ok(used) if used >= state.media_org_daily_bytes => {
                return ApiError::with_code(
                    413,
                    "payload_too_large",
                    "daily upload limit reached for this workspace",
                )
                .into_response();
            }
            Ok(_) => {}
        }
    }
    let content_type = parts
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let cap = state.media_max_bytes.max(0) as usize + MULTIPART_OVERHEAD;
    let Ok(bytes) = read_capped(body, cap).await else {
        return too_large().into_response();
    };
    if !content_type.to_lowercase().starts_with("multipart/") {
        return ApiError::bad_request("expected a multipart body").into_response();
    }
    let Some(multipart) = parse_multipart(&content_type, &bytes) else {
        return ApiError::bad_request("expected a multipart body").into_response();
    };
    let Some(file) = multipart.into_iter().find(|part| part.name == "file") else {
        return ApiError::bad_request("missing 'file' part").into_response();
    };
    let filename = file.filename.clone().unwrap_or_default();
    let head = &file.data[..file.data.len().min(512)];
    let mime = sniff(head, &file.content_type, &filename);
    let (sha, size) = match state
        .blobs
        .write(org, &file.data, state.media_max_bytes)
        .await
    {
        Ok(written) => written,
        Err(BlobError::TooLarge) => return too_large().into_response(),
        Err(BlobError::BadKey) => return ApiError::bad_request("invalid upload").into_response(),
        Err(BlobError::Io(error)) => {
            slog::error(
                "request failed",
                &[
                    ("err", json!(error)),
                    ("request_id", json!(reqctx::current())),
                ],
            );
            return ApiError::internal().into_response();
        }
    };
    let Ok(storage_path) = state.blobs.rel_path(org, &sha) else {
        return ApiError::bad_request("invalid upload").into_response();
    };
    let clean_name = sanitize_filename(&filename);
    let input = NewAttachment {
        org,
        uploader: user,
        scope: &scope,
        scope_id,
        role: &role,
        parent,
        sha256: &sha,
        mime: &mime,
        size_bytes: size,
        filename: &clean_name,
        storage_path: &storage_path,
        width: query_int(&query, "width"),
        height: query_int(&query, "height"),
        duration_ms: query_int(&query, "durationMs"),
        ttl_seconds: state.upload_ttl_seconds as i64,
    };
    match state.store.create_attachment(&input, &state.blobs).await {
        Ok(dto) => json_response(201, &dto),
        Err(error) => map_store_error(&error).into_response(),
    }
}

/// `POST /api/v1/attachments/{id}/commit`.
pub async fn commit_attachment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    let Some(claims) = request.extensions().get::<Claims>().cloned() else {
        return ApiError::unauthorized("missing auth context").into_response();
    };
    let Some(attachment) = valid_uuid(&id) else {
        return ApiError::bad_request("invalid attachment id").into_response();
    };
    let (Some(org), Some(user)) = (valid_uuid(&claims.org_id), valid_uuid(&claims.user_id)) else {
        return ApiError::internal().into_response();
    };
    match state.store.commit_attachment(org, user, attachment).await {
        Ok(()) => empty_response(204),
        Err(error) => map_store_error(&error).into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LinksRequest {
    #[serde(deserialize_with = "null_as_empty")]
    ids: Vec<String>,
}

/// `POST /api/v1/attachments/links`: short-lived signed URLs for the ids the caller may read.
pub async fn attachment_links(State(state): State<AppState>, request: Request<Body>) -> Response {
    let Some(claims) = request.extensions().get::<Claims>().cloned() else {
        return ApiError::unauthorized("missing auth context").into_response();
    };
    let (_, _, body) = split(request).await;
    let Ok(req) = decode_struct::<LinksRequest>(&body, &["ids"]) else {
        return ApiError::bad_request("invalid body").into_response();
    };
    if req.ids.is_empty() {
        return json_response(200, &Vec::<serde_json::Value>::new());
    }
    if req.ids.len() > MAX_LINK_BATCH {
        return ApiError::bad_request(format!("at most {MAX_LINK_BATCH} ids per request"))
            .into_response();
    }
    let ids: Option<Vec<Uuid>> = req.ids.iter().map(|id| valid_uuid(id)).collect();
    let Some(ids) = ids else {
        return ApiError::bad_request("invalid attachment id").into_response();
    };
    let (Some(org), Some(user)) = (valid_uuid(&claims.org_id), valid_uuid(&claims.user_id)) else {
        return ApiError::internal().into_response();
    };
    let allowed = match state
        .store
        .authorize_attachment_reads(org, user, &ids)
        .await
    {
        Ok(allowed) => allowed,
        Err(error) => return map_store_error(&error).into_response(),
    };
    let expires = now_unix() + state.media_url_ttl_seconds;
    let expires_at = bliss_observability::time::UtcTime::new(expires, 0).rfc3339_nano();
    let links: Vec<serde_json::Value> = allowed
        .iter()
        .map(|id| {
            let token = state.signer.sign(&Grant {
                attachment_id: id.to_string(),
                org_id: org.to_string(),
                user_id: user.to_string(),
                exp_unix: expires,
                kind: KIND_ATTACHMENT.to_owned(),
            });
            json!({ "id": id.to_string(), "url": format!("/media/{id}?t={token}"), "expiresAt": expires_at })
        })
        .collect();
    json_response(200, &links)
}

/// `http.ServeContent` for an in-memory body: single `Range`, `If-None-Match` against the ETag already in `response_headers`.
pub fn serve_bytes(
    request_headers: &HeaderMap,
    data: Vec<u8>,
    mut response_headers: Vec<(&'static str, String)>,
) -> Response {
    let etag = response_headers
        .iter()
        .find(|(name, _)| *name == "etag")
        .map(|(_, value)| value.clone());
    if let (Some(etag), Some(candidate)) = (
        &etag,
        request_headers
            .get("if-none-match")
            .and_then(|v| v.to_str().ok()),
    ) && candidate
        .split(',')
        .any(|c| c.trim() == etag || c.trim() == "*")
    {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        for (name, value) in response_headers {
            if let Ok(value) = HeaderValue::from_str(&value) {
                response.headers_mut().insert(name, value);
            }
        }
        return response;
    }
    let total = data.len();
    let range = request_headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .and_then(|value| parse_range(value, total));
    let (status, body, content_range) = match range {
        Some(Some((start, end))) => (
            StatusCode::PARTIAL_CONTENT,
            data[start..=end].to_vec(),
            Some(format!("bytes {start}-{end}/{total}")),
        ),
        Some(None) => {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{total}")) {
                response.headers_mut().insert("content-range", value);
            }
            return response;
        }
        None => (StatusCode::OK, data, None),
    };
    response_headers.push(("accept-ranges", "bytes".to_owned()));
    if let Some(value) = content_range {
        response_headers.push(("content-range", value));
    }
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    for (name, value) in response_headers {
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

/// `Some(Some(range))` satisfiable, `Some(None)` not satisfiable, `None` no/ignored range (single `bytes=a-b` only).
fn parse_range(value: &str, total: usize) -> Option<Option<(usize, usize)>> {
    let spec = value.strip_prefix("bytes=")?;
    if spec.contains(',') || total == 0 {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    let (first, last) = if start.is_empty() {
        let suffix: usize = end.parse().ok()?;
        if suffix == 0 {
            return Some(None);
        }
        (total.saturating_sub(suffix), total - 1)
    } else {
        let first: usize = start.parse().ok()?;
        let last = if end.is_empty() {
            total - 1
        } else {
            end.parse::<usize>().ok()?.min(total - 1)
        };
        (first, last)
    };
    if first >= total || first > last {
        Some(None)
    } else {
        Some(Some((first, last)))
    }
}

/// `GET /media/{id}?t=...[&dl=1]` (SIGNED, outside `/api/v1`).
pub async fn download_media(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    let (headers, query, _) = split(request).await;
    let denied =
        || ApiError::with_code(403, "forbidden", "invalid or expired link").into_response();
    let Some(grant) = state.signer.verify(query_get(&query, "t"), now_unix()) else {
        return denied();
    };
    if id != grant.attachment_id || grant.kind != KIND_ATTACHMENT {
        return denied();
    }
    if state.auth.guard.org_suspended(&grant.org_id).await {
        return ApiError::with_code(403, "forbidden", "organization suspended").into_response();
    }
    let (Some(org), Some(user), Some(attachment)) = (
        valid_uuid(&grant.org_id),
        valid_uuid(&grant.user_id),
        valid_uuid(&id),
    ) else {
        return denied();
    };
    let dto = match state
        .store
        .get_attachment_for_download(org, user, attachment)
        .await
    {
        Ok(dto) => dto,
        Err(error) => return map_store_error(&error).into_response(),
    };
    let data = match state.blobs.read(org, &dto.sha256).await {
        Ok(data) => data,
        Err(_) => {
            slog::error(
                "media blob missing",
                &[
                    ("attachment_id", json!(id)),
                    ("sha256", json!(dto.sha256)),
                    ("request_id", json!(reqctx::current())),
                ],
            );
            return ApiError::with_code(404, "not_found", "file not found").into_response();
        }
    };
    let (content_type, disposition) =
        serve_headers(&dto.mime, &dto.filename, query_get(&query, "dl") == "1");
    serve_bytes(
        &headers,
        data,
        vec![
            ("content-type", content_type),
            ("content-disposition", disposition),
            ("x-content-type-options", "nosniff".to_owned()),
            ("cache-control", "private, max-age=600, immutable".to_owned()),
            ("etag", format!("\"{}\"", dto.sha256)),
            (
                "content-security-policy",
                "default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; sandbox".to_owned(),
            ),
        ],
    )
}

/// `GET /internal/mail/{mailId}/attachments/{id}?orgId=` (email-worker): the bytes of a file attached to a SENT mail.
pub async fn internal_mail_attachment(
    State(state): State<AppState>,
    Path((mail_id, id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    let (headers, query, _) = split(request).await;
    if let Err(error) = internal_ok(&headers, &state.internal_token) {
        return error.into_response();
    }
    let Some(org) = valid_uuid(query_get(&query, "orgId")) else {
        return ApiError::bad_request("invalid orgId").into_response();
    };
    let (Some(mail), Some(attachment)) = (valid_uuid(&mail_id), valid_uuid(&id)) else {
        return map_store_error(&StoreError::NotFound).into_response();
    };
    let (sha, _mime, _size, _name) = match state
        .store
        .get_sent_mail_attachment(org, mail, attachment)
        .await
    {
        Ok(found) => found,
        Err(error) => return map_store_error(&error).into_response(),
    };
    match state.blobs.read(org, &sha).await {
        Ok(data) => serve_bytes(
            &headers,
            data,
            vec![
                ("content-type", "application/octet-stream".to_owned()),
                ("content-disposition", "attachment".to_owned()),
                ("x-content-type-options", "nosniff".to_owned()),
            ],
        ),
        Err(_) => {
            slog::error(
                "mail attachment blob missing",
                &[
                    ("mail_id", json!(mail_id)),
                    ("attachment_id", json!(id)),
                    ("sha256", json!(sha)),
                ],
            );
            ApiError::with_code(404, "not_found", "file not found").into_response()
        }
    }
}

/// `DELETE /api/v1/mail/drafts/{id}/attachments/{attachmentId}`.
pub async fn remove_draft_attachment(
    State(state): State<AppState>,
    Path((id, attachment_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Response {
    let Some(claims) = request.extensions().get::<Claims>().cloned() else {
        return ApiError::unauthorized("missing auth context").into_response();
    };
    let (Some(mail), Some(attachment)) = (valid_uuid(&id), valid_uuid(&attachment_id)) else {
        return ApiError::bad_request("invalid id").into_response();
    };
    let (Some(org), Some(user)) = (valid_uuid(&claims.org_id), valid_uuid(&claims.user_id)) else {
        return ApiError::internal().into_response();
    };
    match state
        .store
        .remove_draft_attachment(org, user, mail, attachment)
        .await
    {
        Ok(unreferenced) => {
            if let Some(sha) = unreferenced
                && let Err(error) =
                    crate::store::purge::remove_blob(&state.media_root, org, &sha).await
            {
                slog::error(
                    "draft attachment blob unlink failed",
                    &[
                        ("mail_id", json!(id)),
                        ("attachment_id", json!(attachment_id)),
                        ("err", json!(error.to_string())),
                    ],
                );
            }
            empty_response(204)
        }
        Err(error) => map_store_error(&error).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing_follows_http_serve_content() {
        assert_eq!(parse_range("bytes=0-3", 10), Some(Some((0, 3))));
        assert_eq!(parse_range("bytes=5-", 10), Some(Some((5, 9))));
        assert_eq!(parse_range("bytes=-3", 10), Some(Some((7, 9))));
        assert_eq!(
            parse_range("bytes=0-99", 10),
            Some(Some((0, 9))),
            "end is clamped"
        );
        assert_eq!(parse_range("bytes=20-30", 10), Some(None));
        assert_eq!(
            parse_range("bytes=0-1,4-5", 10),
            None,
            "multi-range is ignored (served whole)"
        );
        assert_eq!(parse_range("items=0-1", 10), None);
    }

    #[test]
    fn if_none_match_gets_304_and_ranges_get_206() {
        let mut request = HeaderMap::new();
        request.insert("if-none-match", HeaderValue::from_static("\"abc\""));
        let response = serve_bytes(
            &request,
            b"data".to_vec(),
            vec![("etag", "\"abc\"".to_owned())],
        );
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        let mut ranged = HeaderMap::new();
        ranged.insert("range", HeaderValue::from_static("bytes=1-2"));
        let response = serve_bytes(&ranged, b"abcd".to_vec(), vec![]);
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()["content-range"], "bytes 1-2/4");
    }

    #[test]
    fn query_int_bounds() {
        let query = parse_query("width=10&height=-1&durationMs=abc&x=2000000000");
        assert_eq!(query_int(&query, "width"), Some(10));
        assert_eq!(query_int(&query, "height"), None);
        assert_eq!(query_int(&query, "durationMs"), None);
        assert_eq!(query_int(&query, "x"), None);
        assert_eq!(query_int(&query, "missing"), None);
    }
}

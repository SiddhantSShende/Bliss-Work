//! In-app Office previews: ports of `internal/media/preview.go` (`PreviewSpec`, `PreviewFor`), `internal/convert`
//! (`Client`, `Service`: singleflight, in-flight semaphore, remembered deterministic failures, busy retry) and
//! `internal/api/media_preview.go` (`GET /media/{id}/preview`, on the SAME signed link as `GET /media/{id}`).
//!
//! The sandbox is `services/doc-converter` (`POST {CONVERTER_URL}/convert?kind=...`); with `CONVERTER_URL` empty every
//! preview answers `503 service_unavailable` and the app falls back to Download, exactly as in Go.
//!
//! DIFFERENCES (also in the migration doc): the source blob is read into memory (bounded by `PREVIEW_MAX_INPUT_BYTES`,
//! default `MEDIA_MAX_BYTES`) and the artifact is buffered up to `PREVIEW_MAX_OUTPUT_BYTES` before the atomic write, where Go
//! streams both ways (`reqwest` is locked without its `stream` feature); the per-user preview budget is the per-pod
//! limiter (Go: fleet-wide when `WithSharedRateLimits` is on); `Last-Modified` is not emitted.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

use crate::apierror::{ApiError, map_store_error};
use crate::app::AppState;
use crate::config::PreviewConfig;
use crate::http::{query_get, split, valid_uuid};
use crate::media::{BlobStore, KIND_ATTACHMENT, sanitize_filename, serve_headers};
use crate::media_api::{now_unix, serve_bytes};
use crate::{reqctx, slog};

const OLE_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";

/// `MagicLen`: how many leading bytes the magic check needs (the longest magic).
pub const MAGIC_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Artifact {
    Pdf,
    Sheets,
}

impl Artifact {
    /// The sandbox's `X-Preview-Kind` answer for this artifact.
    fn header_value(self) -> &'static str {
        match self {
            Artifact::Pdf => "pdf",
            Artifact::Sheets => "sheets",
        }
    }
}

/// `PreviewSpec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSpec {
    /// The sandbox's `?kind=` and the file extension: doc, docx, ...
    pub kind: &'static str,
    pub artifact: Artifact,
    magic: &'static [u8],
}

impl PreviewSpec {
    /// The derivative name (`v1.pdf` / `v1.json`).
    pub fn variant(&self) -> &'static str {
        match self.artifact {
            Artifact::Pdf => "v1.pdf",
            Artifact::Sheets => "v1.json",
        }
    }
    pub fn content_type(&self) -> &'static str {
        match self.artifact {
            Artifact::Pdf => "application/pdf",
            Artifact::Sheets => "application/json",
        }
    }
    pub fn file_ext(&self) -> &'static str {
        match self.artifact {
            Artifact::Pdf => "pdf",
            Artifact::Sheets => "json",
        }
    }
    /// `MagicOK`: the file really is the format its extension claims (the sandbox is never fed an arbitrary file).
    pub fn magic_ok(&self, head: &[u8]) -> bool {
        head.starts_with(self.magic)
    }
}

/// `PreviewFor`: by extension only (case-insensitive); a bare `.docx` (no stem) is not previewable.
pub fn preview_for(filename: &str) -> Option<PreviewSpec> {
    let name = filename.trim();
    // `filepath.Ext`: from the last dot of the final path element.
    let element_start = name.rfind('/').map_or(0, |i| i + 1);
    let ext = match name[element_start..].rfind('.') {
        Some(i) => &name[element_start + i..],
        None => "",
    };
    if name[..name.len() - ext.len()].trim().is_empty() {
        return None;
    }
    let (kind, artifact, magic) = match ext.trim_start_matches('.').to_lowercase().as_str() {
        "doc" => ("doc", Artifact::Pdf, OLE_MAGIC),
        "docx" => ("docx", Artifact::Pdf, ZIP_MAGIC),
        "ppt" => ("ppt", Artifact::Pdf, OLE_MAGIC),
        "pptx" => ("pptx", Artifact::Pdf, ZIP_MAGIC),
        "xls" => ("xls", Artifact::Sheets, OLE_MAGIC),
        "xlsx" => ("xlsx", Artifact::Sheets, ZIP_MAGIC),
        _ => return None,
    };
    Some(PreviewSpec {
        kind,
        artifact,
        magic,
    })
}

/// `convert.Err*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    Unsupported,
    TooLarge,
    Unconvertible,
    Limit,
    Timeout,
    Busy,
    Unavailable,
    BadArtifact,
    /// A local failure writing the artifact (Go: any non-sentinel error -> 500). Never remembered.
    Internal,
}

impl ConvertError {
    /// `Deterministic`: the same input will fail the same way, so the failure is remembered for a while.
    fn deterministic(self) -> bool {
        matches!(
            self,
            ConvertError::Unsupported
                | ConvertError::TooLarge
                | ConvertError::Unconvertible
                | ConvertError::Limit
                | ConvertError::Timeout
                | ConvertError::BadArtifact
        )
    }
}

/// `codeErrors`: the sandbox's `{"code": ...}` failure vocabulary.
fn code_error(code: &str) -> Option<ConvertError> {
    Some(match code {
        "unsupported" => ConvertError::Unsupported,
        "too_large" => ConvertError::TooLarge,
        "unconvertible" => ConvertError::Unconvertible,
        "limit" => ConvertError::Limit,
        "timeout" => ConvertError::Timeout,
        "busy" => ConvertError::Busy,
        _ => return None,
    })
}

/// Read a response body up to `limit` bytes; the flag says more than `limit` was available.
async fn read_limited(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<(Vec<u8>, bool), ConvertError> {
    let mut out: Vec<u8> = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if out.len() + chunk.len() > limit {
                    let room = limit.saturating_sub(out.len());
                    out.extend_from_slice(&chunk[..room]);
                    return Ok((out, true));
                }
                out.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok((out, false)),
            Err(error) => {
                return Err(if error.is_timeout() {
                    ConvertError::Timeout
                } else {
                    ConvertError::Unavailable
                });
            }
        }
    }
}

/// `convert.Client.Convert`: POST the document, validate the artifact, return its bytes.
async fn convert_remote(
    client: &reqwest::Client,
    base: &str,
    spec: PreviewSpec,
    input: Vec<u8>,
    max_output: i64,
    max_sheets: i64,
) -> Result<Vec<u8>, ConvertError> {
    let url = format!("{base}/convert?kind={}", spec.kind); // kind is one of six fixed ASCII words
    let request = client
        .post(url)
        .header("content-type", "application/octet-stream")
        .body(input);
    let mut response = match request.send().await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return Err(ConvertError::Timeout),
        Err(_) => return Err(ConvertError::Unavailable),
    };
    if response.status() != StatusCode::OK {
        // `decodeFailure`: at most 1 KiB of `{"code": ...}`.
        let (body, _) = read_limited(&mut response, 1024).await.unwrap_or_default();
        let code = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|value| {
                value
                    .get("code")
                    .and_then(|code| code.as_str())
                    .map(str::to_owned)
            });
        return Err(code
            .as_deref()
            .and_then(code_error)
            .unwrap_or(ConvertError::Unavailable));
    }
    let kind_header = response
        .headers()
        .get("x-preview-kind")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if kind_header != spec.artifact.header_value() {
        return Err(ConvertError::BadArtifact);
    }
    match spec.artifact {
        Artifact::Pdf => {
            let (body, exceeded) = read_limited(
                &mut response,
                usize::try_from(max_output.max(0)).unwrap_or(usize::MAX),
            )
            .await?;
            if !body.starts_with(b"%PDF-") {
                return Err(ConvertError::BadArtifact);
            }
            if exceeded {
                return Err(ConvertError::Limit); // blob.ErrTooLarge from PutDerived
            }
            Ok(body)
        }
        Artifact::Sheets => {
            let (body, exceeded) = read_limited(
                &mut response,
                usize::try_from(max_sheets.max(0)).unwrap_or(usize::MAX),
            )
            .await?;
            if exceeded {
                return Err(ConvertError::Limit);
            }
            if serde_json::from_slice::<serde_json::Value>(&body).is_err() {
                return Err(ConvertError::BadArtifact);
            }
            if body.len() as i64 > max_output {
                return Err(ConvertError::Limit);
            }
            Ok(body)
        }
    }
}

struct Failure {
    error: ConvertError,
    until: Instant,
}

struct Inner {
    blobs: BlobStore,
    client: reqwest::Client,
    base: String,
    wait: Duration,
    run_timeout: Duration,
    max_output: i64,
    max_sheets: i64,
    failure_ttl: Duration,
    failure_limit: usize,
    busy_retry: Duration,
    sem: Semaphore,
    fails: Mutex<HashMap<String, Failure>>,
    /// `singleflight`: one conversion per `(org, sha, variant)`; every waiter watches the same result.
    #[allow(
        clippy::type_complexity,
        reason = "one-off nested type; a named alias would not clarify it"
    )]
    flight: Mutex<HashMap<String, watch::Receiver<Option<Result<(), ConvertError>>>>>,
}

/// `convert.Service`.
#[derive(Clone)]
pub struct PreviewService {
    inner: Arc<Inner>,
}

fn cache_key(org: Uuid, sha: &str, spec: PreviewSpec) -> String {
    format!("{org}/{sha}/{}", spec.variant())
}

impl PreviewService {
    pub fn new(blobs: BlobStore, config: &PreviewConfig) -> Result<Self, String> {
        let run_timeout = Duration::from_secs(config.run_timeout_seconds.max(1) as u64);
        let client = reqwest::Client::builder()
            .timeout(run_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("preview client: {error}"))?;
        Ok(Self {
            inner: Arc::new(Inner {
                blobs,
                client,
                base: config.converter_url.clone(),
                wait: Duration::from_secs(config.wait_seconds.max(0) as u64),
                run_timeout,
                max_output: config.max_output_bytes,
                max_sheets: config.max_sheets_bytes,
                failure_ttl: Duration::from_secs(config.failure_ttl_seconds.max(0) as u64),
                failure_limit: 1024,
                busy_retry: Duration::from_secs(1),
                sem: Semaphore::new(config.max_in_flight.max(1) as usize),
                fails: Mutex::new(HashMap::new()),
                flight: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// `Ready`: the derivative already exists.
    pub async fn ready(&self, org: Uuid, sha: &str, spec: PreviewSpec) -> bool {
        self.inner
            .blobs
            .derived_exists(org, sha, spec.variant())
            .await
    }

    /// `Remembered`: a recent deterministic failure for this exact input, if any.
    pub fn remembered(&self, org: Uuid, sha: &str, spec: PreviewSpec) -> Result<(), ConvertError> {
        let key = cache_key(org, sha, spec);
        let mut fails = self
            .inner
            .fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match fails.get(&key) {
            None => Ok(()),
            Some(failure) if Instant::now() > failure.until => {
                fails.remove(&key);
                Ok(())
            }
            Some(failure) => Err(failure.error),
        }
    }

    fn remember(&self, key: String, error: ConvertError) {
        let mut fails = self
            .inner
            .fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if fails.len() >= self.inner.failure_limit {
            let now = Instant::now();
            fails.retain(|_, failure| now <= failure.until);
            if fails.len() >= self.inner.failure_limit
                && let Some(victim) = fails.keys().next().cloned()
            {
                fails.remove(&victim);
            }
        }
        fails.insert(
            key,
            Failure {
                error,
                until: Instant::now() + self.inner.failure_ttl,
            },
        );
    }

    /// `Ensure`: `Ok(true)` once the derivative exists, `Ok(false)` when the conversion is still running after `wait`
    /// (the handler answers `202 pending`), `Err` for a failed conversion. Concurrent calls for one input share ONE
    /// conversion, which runs to completion even if every waiter goes away (Go: `context.Background()`).
    pub async fn ensure(
        &self,
        org: Uuid,
        sha: &str,
        spec: PreviewSpec,
    ) -> Result<bool, ConvertError> {
        if self.ready(org, sha, spec).await {
            return Ok(true);
        }
        self.remembered(org, sha, spec)?;
        let key = cache_key(org, sha, spec);
        let mut receiver = {
            let mut flight = self
                .inner
                .flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match flight.get(&key) {
                Some(existing) => existing.clone(),
                None => {
                    let (sender, receiver) = watch::channel(None);
                    flight.insert(key.clone(), receiver.clone());
                    let service = self.clone();
                    let sha = sha.to_owned();
                    let key = key.clone();
                    tokio::spawn(async move {
                        let result = service.run(org, &sha, spec).await;
                        if let Err(error) = result
                            && error.deterministic()
                        {
                            service.remember(key.clone(), error);
                        }
                        let _ = sender.send(Some(result));
                        service
                            .inner
                            .flight
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&key);
                    });
                    receiver
                }
            }
        };
        match tokio::time::timeout(self.inner.wait, receiver.wait_for(|value| value.is_some()))
            .await
        {
            Ok(Ok(value)) => match *value {
                Some(Ok(())) => Ok(true),
                Some(Err(error)) => Err(error),
                None => Ok(false),
            },
            // The task vanished without publishing (a panic): the safe reading is "not ready".
            Ok(Err(_)) => Ok(false),
            Err(_) => Ok(false),
        }
    }

    /// `run`: wait for a free slot (within the run timeout), then convert, retrying while the sandbox says `busy`.
    async fn run(&self, org: Uuid, sha: &str, spec: PreviewSpec) -> Result<(), ConvertError> {
        let deadline = tokio::time::Instant::now() + self.inner.run_timeout;
        let _permit = match tokio::time::timeout_at(deadline, self.inner.sem.acquire()).await {
            Ok(Ok(permit)) => permit,
            _ => return Err(ConvertError::Busy),
        };
        let mut saw_busy = false;
        loop {
            let result =
                match tokio::time::timeout_at(deadline, self.convert_once(org, sha, spec)).await {
                    Ok(result) => result,
                    Err(_) => Err(ConvertError::Timeout),
                };
            match result {
                Ok(()) => return Ok(()),
                Err(ConvertError::Busy) => saw_busy = true,
                Err(_) if saw_busy && tokio::time::Instant::now() >= deadline => {
                    return Err(ConvertError::Busy);
                }
                Err(error) => return Err(error),
            }
            if tokio::time::timeout_at(deadline, tokio::time::sleep(self.inner.busy_retry))
                .await
                .is_err()
            {
                return Err(ConvertError::Busy);
            }
        }
    }

    async fn convert_once(
        &self,
        org: Uuid,
        sha: &str,
        spec: PreviewSpec,
    ) -> Result<(), ConvertError> {
        let input = self
            .inner
            .blobs
            .read(org, sha)
            .await
            .map_err(|_| ConvertError::Unavailable)?;
        let artifact = convert_remote(
            &self.inner.client,
            &self.inner.base,
            spec,
            input,
            self.inner.max_output,
            self.inner.max_sheets,
        )
        .await?;
        match self
            .inner
            .blobs
            .put_derived(org, sha, spec.variant(), &artifact, self.inner.max_output)
            .await
        {
            Ok(()) => Ok(()),
            Err(crate::media::BlobError::TooLarge) => Err(ConvertError::Limit),
            Err(_) => Err(ConvertError::Internal),
        }
    }
}

// ───────────────────────────── handler ─────────────────────────────

fn preview_unavailable(message: &'static str) -> ApiError {
    let mut error = ApiError::with_code(503, "service_unavailable", message);
    error.retry_after = Some("10");
    error
}

/// `previewError`.
fn preview_error(error: ConvertError) -> ApiError {
    match error {
        ConvertError::Unsupported => ApiError::with_code(
            415,
            "unsupported_media",
            "this file type cannot be previewed",
        ),
        ConvertError::TooLarge => ApiError::with_code(
            413,
            "payload_too_large",
            "this file is too large to preview",
        ),
        ConvertError::Unconvertible
        | ConvertError::Limit
        | ConvertError::Timeout
        | ConvertError::BadArtifact => {
            ApiError::with_code(422, "preview_failed", "this file could not be previewed")
        }
        ConvertError::Busy | ConvertError::Unavailable => {
            preview_unavailable("previews are temporarily unavailable")
        }
        ConvertError::Internal => {
            slog::error(
                "preview failed",
                &[
                    ("error", json!("internal")),
                    ("request_id", json!(reqctx::current())),
                ],
            );
            ApiError::internal()
        }
    }
}

/// `noStore`: set once the attachment lookup succeeded, so every later answer (errors included) carries it.
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}

fn log_preview(spec: PreviewSpec, result: &str, started: Instant) {
    slog::info(
        "preview",
        &[
            ("kind", json!(spec.kind)),
            ("result", json!(result)),
            ("ms", json!(started.elapsed().as_millis().to_string())),
            ("request_id", json!(reqctx::current())),
        ],
    );
}

/// `GET /media/{id}/preview?t=` (`previewMedia`): same signed grant as the download, never a JWT.
pub async fn preview_media(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request<Body>,
) -> Response {
    let started = Instant::now();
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
    let Some(service) = state.preview.clone() else {
        return no_store(preview_unavailable("previews are not available").into_response());
    };
    let Some(spec) = preview_for(&dto.filename) else {
        return no_store(
            ApiError::with_code(
                415,
                "unsupported_media",
                "this file type cannot be previewed",
            )
            .into_response(),
        );
    };
    let (head, size) = match state.blobs.head(org, &dto.sha256, MAGIC_LEN).await {
        Ok(found) => found,
        Err(_) => {
            return no_store(
                ApiError::with_code(404, "not_found", "file not found").into_response(),
            );
        }
    };
    if size == 0 || !spec.magic_ok(&head) {
        return no_store(
            ApiError::with_code(415, "unsupported_media", "this file cannot be previewed")
                .into_response(),
        );
    }
    if size as i64 > state.preview_cfg.max_input_bytes {
        return no_store(
            ApiError::with_code(
                413,
                "payload_too_large",
                "this file is too large to preview",
            )
            .into_response(),
        );
    }

    let mut ready = service.ready(org, &dto.sha256, spec).await;
    if !ready {
        if let Err(error) = service.remembered(org, &dto.sha256, spec) {
            return no_store(preview_error(error).into_response());
        }
        let per_minute =
            u32::try_from(state.preview_cfg.user_per_minute.max(0)).unwrap_or(u32::MAX);
        if !state
            .limiter
            .allow(&format!("preview:{}", grant.user_id), per_minute)
        {
            let mut error = ApiError::with_code(
                429,
                "rate_limited",
                "too many previews requested; try again shortly",
            );
            error.retry_after = Some("30");
            return no_store(error.into_response());
        }
        match service.ensure(org, &dto.sha256, spec).await {
            Ok(done) => ready = done,
            Err(error) => {
                log_preview(spec, "error", started);
                return no_store(preview_error(error).into_response());
            }
        }
    }
    if !ready {
        log_preview(spec, "pending", started);
        let mut response = Response::new(Body::from(r#"{"status":"pending"}"#));
        *response.status_mut() = StatusCode::ACCEPTED;
        let h = response.headers_mut();
        h.insert("retry-after", HeaderValue::from_static("3"));
        h.insert("content-type", HeaderValue::from_static("application/json"));
        return no_store(response);
    }

    // `servePreview`
    let data = match state
        .blobs
        .open_derived(org, &dto.sha256, spec.variant())
        .await
    {
        Ok(data) => data,
        Err(_) => {
            return no_store(
                ApiError::with_code(404, "not_found", "preview not found").into_response(),
            );
        }
    };
    let (content_type, disposition) = serve_headers(
        spec.content_type(),
        &format!("{}.{}", sanitize_filename(&dto.filename), spec.file_ext()),
        false,
    );
    let response = serve_bytes(
        &headers,
        data,
        vec![
            ("content-type", content_type),
            ("content-disposition", disposition),
            ("x-content-type-options", "nosniff".to_owned()),
            ("cache-control", "private, max-age=600, immutable".to_owned()),
            ("etag", format!("\"{}-{}\"", dto.sha256, spec.variant())),
            (
                "content-security-policy",
                "default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; sandbox".to_owned(),
            ),
        ],
    );
    log_preview(spec, "ok", started);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_for_matches_go() {
        assert_eq!(preview_for("report.DOCX").map(|s| s.kind), Some("docx"));
        assert_eq!(preview_for(" a b.xls ").map(|s| s.kind), Some("xls"));
        assert_eq!(
            preview_for("deck.pptx").map(|s| s.artifact),
            Some(Artifact::Pdf)
        );
        assert_eq!(
            preview_for("sheet.xlsx").map(|s| s.variant()),
            Some("v1.json")
        );
        assert!(preview_for(".docx").is_none(), "no stem");
        assert!(preview_for("notes.txt").is_none());
        assert!(preview_for("docx").is_none(), "no dot");
        assert!(
            preview_for("dir.docx/readme").is_none(),
            "the dot is in a directory element"
        );
    }

    #[test]
    fn magic_checks() {
        let docx = preview_for("a.docx").unwrap();
        let doc = preview_for("a.doc").unwrap();
        assert!(docx.magic_ok(b"PK\x03\x04rest"));
        assert!(!docx.magic_ok(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]));
        assert!(doc.magic_ok(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0]));
        assert!(!doc.magic_ok(b"PK"));
    }

    #[test]
    fn failure_vocabulary() {
        assert_eq!(code_error("busy"), Some(ConvertError::Busy));
        assert_eq!(code_error("nope"), None);
        assert!(ConvertError::Limit.deterministic());
        assert!(!ConvertError::Busy.deterministic());
        assert!(!ConvertError::Unavailable.deterministic());
    }

    #[test]
    fn error_mapping_matches_go() {
        assert_eq!(preview_error(ConvertError::Unsupported).status, 415);
        assert_eq!(preview_error(ConvertError::TooLarge).status, 413);
        assert_eq!(preview_error(ConvertError::Timeout).status, 422);
        let busy = preview_error(ConvertError::Busy);
        assert_eq!((busy.status, busy.retry_after), (503, Some("10")));
    }

    #[test]
    fn variants_follow_the_blob_rule() {
        assert!(crate::media::valid_variant("v1.pdf") && crate::media::valid_variant("v12.json"));
        assert!(
            !crate::media::valid_variant("v1234.pdf")
                && !crate::media::valid_variant("v1.exe")
                && !crate::media::valid_variant("1.pdf")
        );
    }
}

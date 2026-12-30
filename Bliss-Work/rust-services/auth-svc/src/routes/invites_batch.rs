//! `routes/invites_batch.py` (+ `doc_converter_client.py`): `POST /auth/invites/batch` and `POST /auth/invites/import/parse`.
//!
//! * Batch: `{"batchId" (1..64), "emails" (1..500, each cut to 320 chars), "role"}`. A prior result for the same `batchId` in the org is returned as is
//!   (`invite_batches`, migration 0032: idempotent against SEQUENTIAL retries). Duplicates in the batch (case-insensitive, trimmed) are reported, never
//!   re-invited. EACH email is its own transaction (a failure on #42 cannot roll back the other 99), at most 5 concurrently: validate the address,
//!   re-verify the caller against the database (any live admin may invite any role), skip existing non-removed members, `resent` if a pending
//!   invite existed else `invited` (both via `invites::create_invite_tx`). Per-item failures carry `str(exc.detail)` (a domain error renders as the
//!   Python dict repr, as legacy). Response keys: `batchId total invited resentExistingInvite skippedExistingMember skippedDuplicateInBatch failed[{email,reason}]`.
//! * Import parse (preview only, creates nothing): multipart `file` (max 2 MiB; 413 `file is too large`, 400 `file is empty`, 415 for other extensions),
//!   optional `column` query. `.txt/.csv`: UTF-8 lines, optional header, deduped. `.xlsx/.xls`: ONLY the doc-converter sandbox opens Office files; the reply is
//!   accepted only as the `X-Preview-Kind: sheets` JSON artifact; ambiguous multi-column sheets answer `ambiguousColumns`. The multipart body is parsed by
//!   hand (the `multer`/axum-multipart crates are not in the lock).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::members::require_live_admin;
use crate::routes::auth::query_pairs;
use crate::routes::invites::create_invite_tx;
use crate::security::{OrgAdmin, Principal, RequestCtx, enforce_origin};
use crate::state::AppState;
use crate::validate::{self, Fields};

pub const MAX_BATCH_EMAILS: usize = 500;
const BATCH_CONCURRENCY: usize = 5;
const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;
const EMAIL_HEADERS: [&str; 4] = ["email", "email address", "e-mail", "work email"];

#[derive(Clone, Debug, PartialEq)]
enum Bucket {
    Invited,
    Resent,
    SkippedMember,
    Failed(String),
}

async fn invite_one(
    state: &AppState,
    principal: &Principal,
    role: &str,
    raw_email: &str,
    ctx: &RequestCtx,
) -> Bucket {
    let Ok(email) = validate::email(raw_email.trim()) else {
        return Bucket::Failed("not a valid email address".to_owned());
    };
    let outcome: ApiResult<Bucket> = async {
        let mut tx = dbx::begin_org_str(&state.db, &principal.org_id).await?;
        // Runs INSIDE each email's own transaction, so an admin demoted, suspended or signed out part-way through a large batch stops inviting from
        // that item on. Any live admin may invite with any role, `org_admin` included.
        require_live_admin(&mut tx, principal).await?;
        let bidx = state.cryptor.blind_index(&email);
        let member: Option<String> = sqlx::query_scalar(
            "SELECT status FROM users WHERE org_id = $1::uuid AND email_bidx = $2",
        )
        .bind(&principal.org_id)
        .bind(bidx.to_vec())
        .fetch_optional(&mut *tx.conn())
        .await?;
        if member.is_some_and(|s| s != "removed") {
            return Ok(Bucket::SkippedMember);
        }
        let had_pending = sqlx::query_scalar::<_, i32>(
            "SELECT 1 FROM invites WHERE org_id = $1::uuid AND email = $2 AND status = 'pending'",
        )
        .bind(&principal.org_id)
        .bind(&email)
        .fetch_optional(&mut *tx.conn())
        .await?
        .is_some();
        create_invite_tx(state, &mut tx, &email, role, principal, ctx).await?;
        tx.commit().await?;
        Ok(if had_pending {
            Bucket::Resent
        } else {
            Bucket::Invited
        })
    }
    .await;
    match outcome {
        Ok(b) => b,
        // `str(exc.detail)`: a plain detail is its text; a domain detail is the Python repr of its dict.
        Err(e) if e.status < 500 => {
            let reason = match &e.code {
                Some(code) => {
                    let mut m = serde_json::Map::new();
                    m.insert("code".into(), json!(code));
                    m.insert("message".into(), json!(e.message));
                    if let Some(Value::Object(extra)) = &e.details {
                        m.extend(extra.clone());
                    }
                    bliss_authz::py_repr(&Value::Object(m))
                }
                None => e.message.clone(),
            };
            Bucket::Failed(reason)
        }
        Err(_) => Bucket::Failed("could not process this invite".to_owned()),
    }
}

pub async fn create_invite_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let batch_id = f.str_req("batchId", 1, 64);
    let role = match f.raw("role").cloned() {
        None => {
            f.push(FieldIssue::body_missing("role"));
            None
        }
        Some(Value::String(r)) if r == "org_admin" || r == "member" => Some(r),
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "role"],
                "Input should be 'org_admin' or 'member'",
            ));
            None
        }
    };
    let mut emails: Vec<String> = Vec::new();
    match f.raw("emails").cloned() {
        None => f.push(FieldIssue::body_missing("emails")),
        Some(Value::Array(a)) if (1..=MAX_BATCH_EMAILS).contains(&a.len()) => {
            for (i, v) in a.iter().enumerate() {
                match v.as_str() {
                    Some(s) => emails.push(s.chars().take(320).collect()),
                    None => f.push(FieldIssue::at(
                        "string_type",
                        vec!["body".into(), "emails".into(), Value::from(i as u64)],
                        "Input should be a valid string",
                    )),
                }
            }
        }
        Some(Value::Array(a)) if a.is_empty() => f.push(FieldIssue::new(
            "too_short",
            &["body", "emails"],
            "List should have at least 1 item after validation, not 0",
        )),
        Some(Value::Array(a)) => f.push(FieldIssue::new(
            "too_long",
            &["body", "emails"],
            format!(
                "List should have at most {MAX_BATCH_EMAILS} items after validation, not {}",
                a.len()
            ),
        )),
        Some(_) => f.push(FieldIssue::new(
            "list_type",
            &["body", "emails"],
            "Input should be a valid list",
        )),
    }
    f.finish()?;
    let (Some(batch_id), Some(role)) = (batch_id, role) else {
        return Err(ApiErr::internal());
    };

    // Cached result of an earlier attempt of the same batch.
    {
        let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
        let cached: Option<String> =
            sqlx::query_scalar("SELECT result::text FROM invite_batches WHERE id = $1::uuid")
                .bind(&batch_id)
                .fetch_optional(&mut *tx.conn())
                .await?;
        tx.commit().await?;
        if let Some(text) = cached {
            return Ok(Json(
                serde_json::from_str(&text).map_err(|_| ApiErr::internal())?,
            ));
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let (mut to_process, mut skipped_duplicate): (Vec<String>, Vec<String>) =
        (Vec::new(), Vec::new());
    for email in &emails {
        if seen.insert(email.trim().to_lowercase()) {
            to_process.push(email.clone());
        } else {
            skipped_duplicate.push(email.clone());
        }
    }
    let semaphore = Arc::new(Semaphore::new(BATCH_CONCURRENCY));
    let mut set: JoinSet<(usize, Bucket)> = JoinSet::new();
    for (index, email) in to_process.iter().cloned().enumerate() {
        let (state, principal, role, ctx, semaphore) = (
            state.clone(),
            p.clone(),
            role.clone(),
            ctx.clone(),
            Arc::clone(&semaphore),
        );
        set.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            (
                index,
                invite_one(&state, &principal, &role, &email, &ctx).await,
            )
        });
    }
    let mut outcomes: Vec<Option<Bucket>> = vec![None; to_process.len()];
    while let Some(joined) = set.join_next().await {
        if let Ok((index, bucket)) = joined {
            outcomes[index] = Some(bucket);
        }
    }
    let (mut invited, mut resent, mut skipped_member, mut failed) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (email, outcome) in to_process.iter().zip(outcomes) {
        match outcome.unwrap_or_else(|| Bucket::Failed("could not process this invite".to_owned()))
        {
            Bucket::Invited => invited.push(email.clone()),
            Bucket::Resent => resent.push(email.clone()),
            Bucket::SkippedMember => skipped_member.push(email.clone()),
            Bucket::Failed(reason) => failed.push(json!({"email": email, "reason": reason})),
        }
    }
    let response = json!({
        "batchId": batch_id, "total": emails.len(), "invited": invited, "resentExistingInvite": resent,
        "skippedExistingMember": skipped_member, "skippedDuplicateInBatch": skipped_duplicate, "failed": failed,
    });
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    // `model_dump_json()`: compact JSON.
    sqlx::query("INSERT INTO invite_batches (id, org_id, created_by, result) VALUES ($1::uuid, $2::uuid, $3::uuid, CAST($4 AS jsonb)) ON CONFLICT (id) DO NOTHING")
        .bind(&batch_id)
        .bind(&p.org_id)
        .bind(&p.user_id)
        .bind(crate::pyjson::dumps_compact(&response))
        .execute(&mut *tx.conn())
        .await?;
    tx.commit().await?;
    tracing::info!(batch_id = %batch_id, org_id = %p.org_id, total = emails.len(), invited = invited.len(), resent = resent.len(), skipped_member = skipped_member.len(), skipped_duplicate = skipped_duplicate.len(), failed = failed.len(), "invite_batch_processed");
    Ok(Json(response))
}

// ── import parse ─────────────────────────────────────────────────────────────

/// Minimal `multipart/form-data` reader: `(field name, filename, bytes)` per part.
#[allow(
    clippy::type_complexity,
    reason = "one-off (name, filename, bytes) tuple list; a named alias would not clarify it"
)]
pub fn parse_multipart(
    content_type: &str,
    body: &[u8],
) -> Option<Vec<(String, Option<String>, Vec<u8>)>> {
    let boundary = content_type
        .split(';')
        .filter_map(|p| p.trim().strip_prefix("boundary="))
        .next()?
        .trim_matches('"');
    let delimiter = format!("--{boundary}").into_bytes();
    let find = |hay: &[u8], needle: &[u8], from: usize| {
        hay[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|i| i + from)
    };
    let mut parts = Vec::new();
    let mut pos = find(body, &delimiter, 0)?;
    loop {
        pos += delimiter.len();
        if body[pos..].starts_with(b"--") {
            break;
        }
        let header_start = if body[pos..].starts_with(b"\r\n") {
            pos + 2
        } else {
            pos
        };
        let header_end = find(body, b"\r\n\r\n", header_start)?;
        let headers = String::from_utf8_lossy(&body[header_start..header_end]).into_owned();
        let data_start = header_end + 4;
        let next = find(body, &delimiter, data_start)?;
        let data_end = if next >= 2 && &body[next - 2..next] == b"\r\n" {
            next - 2
        } else {
            next
        };
        // A part with no body and no CRLF before the next delimiter ends before it starts (`data_end < data_start`):
        // malformed, so refuse the whole body (the caller reports the file as missing) instead of panicking on the slice.
        if data_end < data_start {
            return None;
        }
        let disposition = headers
            .lines()
            .find(|l| l.to_lowercase().starts_with("content-disposition"))?
            .to_owned();
        let attr = |name: &str| {
            let key = format!("{name}=\"");
            disposition
                .find(&key)
                .and_then(|i| disposition[i + key.len()..].split('"').next())
                .map(str::to_owned)
        };
        parts.push((
            attr("name").unwrap_or_default(),
            attr("filename"),
            body[data_start..data_end].to_vec(),
        ));
        pos = next;
    }
    Some(parts)
}

/// Python `csv.reader` for one sheet (RFC 4180 quoting, `\n`/`\r\n` line ends).
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell) = (Vec::new(), Vec::new(), String::new());
    let (mut in_quotes, mut chars) = (false, text.chars().peekable());
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' => in_quotes = true,
            ',' => row.push(std::mem::take(&mut cell)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            c => cell.push(c),
        }
    }
    if any || !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    // csv.reader yields [] for a blank line.
    rows.into_iter()
        .map(|r| {
            if r.len() == 1 && r[0].is_empty() {
                Vec::new()
            } else {
                r
            }
        })
        .collect()
}

fn dedupe<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .filter(|v| seen.insert(v.to_lowercase()))
        .map(str::to_owned)
        .collect()
}

fn parse_text(data: &[u8]) -> ApiResult<Value> {
    let text = std::str::from_utf8(data)
        .map_err(|_| ApiErr::bad_request("file is not valid UTF-8 text"))?;
    let mut lines: Vec<&str> = text.lines().map(str::trim).collect();
    if lines
        .first()
        .is_some_and(|l| EMAIL_HEADERS.contains(&l.trim().to_lowercase().trim_matches('"')))
    {
        lines.remove(0);
    }
    let emails = dedupe(lines.iter().copied().filter(|l| !l.is_empty()));
    Ok(
        json!({"emails": emails.iter().take(MAX_BATCH_EMAILS).collect::<Vec<_>>(), "ambiguousColumns": null, "totalRowsSeen": lines.len(), "truncated": emails.len() > MAX_BATCH_EMAILS}),
    )
}

async fn convert_sheets(state: &AppState, data: &[u8], kind: &str) -> Result<Value, &'static str> {
    let base = &state.settings.doc_converter_base;
    if base.is_empty() {
        return Err("sandbox_unavailable");
    }
    let response = state
        .http
        .post(format!("{base}/convert?kind={kind}"))
        .timeout(std::time::Duration::from_secs(30))
        .header("Content-Type", "application/octet-stream")
        .body(data.to_vec())
        .send()
        .await
        .map_err(|_| "sandbox_unavailable")?;
    if response.status().as_u16() != 200 {
        let code = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|b| b.get("code").and_then(Value::as_str).map(str::to_owned));
        return Err(match code.as_deref() {
            Some("unsupported") => "unsupported",
            Some("too_large") => "too_large",
            Some("unconvertible") => "unconvertible",
            Some("limit") => "limit",
            Some("timeout") => "timeout",
            Some("busy") => "busy",
            _ => "sandbox_unavailable",
        });
    }
    if response
        .headers()
        .get("X-Preview-Kind")
        .and_then(|v| v.to_str().ok())
        != Some("sheets")
    {
        return Err("bad_artifact");
    }
    let artifact: Value = response.json().await.map_err(|_| "bad_artifact")?;
    if artifact.get("sheets").and_then(Value::as_array).is_none() {
        return Err("bad_artifact");
    }
    Ok(artifact)
}

async fn parse_spreadsheet(
    state: &AppState,
    data: &[u8],
    kind: &str,
    column: Option<i64>,
) -> ApiResult<Value> {
    let artifact = convert_sheets(state, data, kind)
        .await
        .map_err(|code| ApiErr::new(422, format!("could not read this spreadsheet ({code})")))?;
    let sheets = artifact
        .get("sheets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(sheet) = sheets.first() else {
        return Err(ApiErr::new(422, "the spreadsheet has no readable sheets"));
    };
    let rows = parse_csv(sheet.get("csv").and_then(Value::as_str).unwrap_or(""));
    let truncated = sheet
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if rows.is_empty() {
        return Ok(
            json!({"emails": [], "ambiguousColumns": null, "totalRowsSeen": 0, "truncated": false}),
        );
    }
    let header: Vec<String> = rows[0].iter().map(|c| c.trim().to_owned()).collect();
    let mut body_rows: Vec<&Vec<String>> = rows.iter().skip(1).collect();
    let header_idx = header
        .iter()
        .position(|c| EMAIL_HEADERS.contains(&c.to_lowercase().as_str()));
    let idx = if let Some(c) = column {
        usize::try_from(c).unwrap_or(usize::MAX)
    } else if let Some(i) = header_idx {
        i
    } else if header.len() == 1 {
        body_rows = rows.iter().collect();
        0
    } else {
        return Ok(
            json!({"emails": [], "ambiguousColumns": header, "totalRowsSeen": rows.len(), "truncated": truncated}),
        );
    };
    let raw: Vec<&str> = body_rows
        .iter()
        .filter_map(|r| r.get(idx))
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .collect();
    let emails = dedupe(raw.into_iter());
    Ok(json!({
        "emails": emails.iter().take(MAX_BATCH_EMAILS).collect::<Vec<_>>(), "ambiguousColumns": null,
        "totalRowsSeen": body_rows.len(), "truncated": truncated || emails.len() > MAX_BATCH_EMAILS,
    }))
}

pub async fn parse_invite_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    OrgAdmin(_p): OrgAdmin,
    uri: Uri,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let pairs = query_pairs(&uri);
    let column = match pairs.iter().find(|(k, _)| k == "column") {
        None => None,
        Some((_, v)) => Some(v.trim().parse::<i64>().map_err(|_| {
            ApiErr::validation(vec![FieldIssue::new(
                "int_parsing",
                &["query", "column"],
                "Input should be a valid integer, unable to parse string as an integer",
            )])
        })?),
    };
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let parts = parse_multipart(content_type, &body).unwrap_or_default();
    let Some((_, filename, data)) = parts.into_iter().find(|(name, _, _)| name == "file") else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["body", "file"],
            "Field required",
        )]));
    };
    if data.len() > MAX_IMPORT_BYTES {
        return Err(ApiErr::new(413, "file is too large"));
    }
    if data.is_empty() {
        return Err(ApiErr::bad_request("file is empty"));
    }
    let name = filename.unwrap_or_default().to_lowercase();
    if name.ends_with(".xlsx") || name.ends_with(".xls") {
        let kind = if name.ends_with(".xls") {
            "xls"
        } else {
            "xlsx"
        };
        return Ok(Json(parse_spreadsheet(&state, &data, kind, column).await?));
    }
    if name.ends_with(".txt") || name.ends_with(".csv") {
        return Ok(Json(parse_text(&data)?));
    }
    Err(ApiErr::new(
        415,
        "only .txt, .csv, .xlsx and .xls are supported",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_extracts_the_file_part() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.csv\"\r\nContent-Type: text/csv\r\n\r\nemail\r\na@b.co\r\n--XX--\r\n";
        let parts = parse_multipart("multipart/form-data; boundary=XX", body).expect("parts");
        assert_eq!(parts.len(), 1);
        assert_eq!(
            (parts[0].0.as_str(), parts[0].1.as_deref()),
            ("file", Some("a.csv"))
        );
        assert_eq!(parts[0].2, b"email\r\na@b.co");
    }

    /// F-1 regression: a part whose body is empty and has no CRLF before the next
    /// delimiter used to make `data_end < data_start` and panic on the slice. It must
    /// now be refused as an unparsable body (`None`) rather than panic.
    #[test]
    fn multipart_empty_part_body_does_not_panic() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.csv\"\r\n\r\n--XX--\r\n";
        assert!(parse_multipart("multipart/form-data; boundary=XX", body).is_none());
    }

    /// An empty part that is well formed (CRLF before the delimiter) still parses, as an empty file.
    #[test]
    fn multipart_well_formed_empty_part_still_parses_as_empty() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.csv\"\r\n\r\n\r\n--XX--\r\n";
        let parts = parse_multipart("multipart/form-data; boundary=XX", body).expect("parts");
        assert_eq!(parts.len(), 1);
        assert!(parts[0].2.is_empty());
    }

    #[test]
    fn csv_reader_handles_quotes_and_blank_lines() {
        let rows = parse_csv("a,\"b,c\",d\n\nx,\"he said \"\"hi\"\"\",z\n");
        assert_eq!(rows[0], vec!["a", "b,c", "d"]);
        assert!(rows[1].is_empty());
        assert_eq!(rows[2][1], "he said \"hi\"");
    }

    #[test]
    fn text_import_skips_a_header_and_dedupes() {
        let v = parse_text(b"Email\nA@x.com\na@X.com\n\nb@x.com\n").expect("parsed");
        assert_eq!(v["emails"], json!(["A@x.com", "b@x.com"]));
        assert_eq!(v["totalRowsSeen"], 4);
    }
}

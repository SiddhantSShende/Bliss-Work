//! AEIV billing integration (`app/billing/{signing,aeiv_client,events,lifecycle,notify,reconcile,scheduler}.py`, `jobs/billing_sync.py`).
//! AEIV is the sole commercial authority; BlissWork only consumes verified entitlements (a browser redirect back from AEIV never activates anything).
//!
//! * **signing** (Appendix A): `AEIV_EVENT_SECRETS` / `AEIV_API_SECRETS` = `kid:secret,...` (kid `[A-Za-z0-9_.-]{1,32}`, secret >= 32 chars). Event
//!   signature `t=<unix>,v1=<hex>[,v1=...]` = HMAC-SHA256(secret, `"<t>." + raw body`), +/-300 s, constant-time, any `v1` may match. Pull requests are signed
//!   over `METHOD\n<path?query>\n<sha256(body)>`. Handover tokens: `v1.<b64url(json {"v":1,"kid",...claims})>.<b64url(HMAC("aeiv-session-v1." + payload))>`.
//! * **client**: signed pull API (the FIRST api key signs), 8 s timeout, no redirects; headers `X-BlissWork-Key-Id`, `X-BlissWork-Signature`.
//! * **inbox** ([`store_event`], [`process_event`]): store first (unique `event_id`; duplicate = no-op), then apply as an idempotent SNAPSHOT: terminal
//!   statuses `processed|stale|conflict|orphaned`; a version not above the last applied for the same subscription is `stale`; a DIFFERENT subscription id
//!   while the stored one is live is a `conflict` (never overwritten, platform alert); unknown org `orphaned`; bugs are `failed` and retried with back-off
//!   (30 s doubling, capped 3600 s; error log at 5 retries). None of these becomes an HTTP 4xx for AEIV.
//! * **lifecycle** ([`recompute`]): the ONE writer of `subscription_status`, `suspend_at`, `grace_ends_at`, `delete_at` after creation; transitions are
//!   recorded in `subscription_transitions`; the deletion job row is scheduled/cancelled; the over-limit flag refreshed.
//! * **notices** ([`notify`], [`notify_platform`]): one `billing.notice` per active admin on `auth.events`, exactly-once via `billing_notifications`
//!   (org, kind, dedup key) inserted in the SAME transaction; the recipient email rides the outbox row only (stripped before Kafka).
//! * **reconcile / scheduler / sync**: [`pull_snapshot`] here; the feed pull (own checkpoints, persistent late replay) and donation reconciliation are in
//!   `feed.rs`; [`tick`] (never moves an org INTO `SUSPENDED` without asking AEIV first when AEIV is configured and the org is not on a
//!   complimentary grant; an unreachable AEIV holds the suspension back); the 15-minute job (advisory lock, run ledger, health check) is `billing_sync.rs`.
//! * **donations**: a stored `donation.*` event never touches the subscription state machine; the envelope is handed to billing-svc (`billing_svc.rs`)
//!   and the inbox status is whatever billing-svc answered (see [`apply_donation`]).
//!
//! Timestamps are epoch seconds for the pure resolver and PostgreSQL-rendered strings for payloads (D-C1).
//!
//! STATUS: written without a compiler; never compiled or executed.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bliss_db::Tx;
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::billing::{self, ANCHOR_SQL, Policy, Status, facts_from_row, lock_row, resolve};
use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::members::active_admin_ids;
use crate::service;
use crate::state::AppState;
use crate::tokens;

pub const TOLERANCE_SECONDS: i64 = 300;
pub const NIL_ORG: &str = "00000000-0000-0000-0000-000000000000";
pub const RECEIVED: &str = "received";
pub const PROCESSED: &str = "processed";
pub const STALE: &str = "stale";
pub const CONFLICT: &str = "conflict";
pub const ORPHANED: &str = "orphaned";
pub const FAILED: &str = "failed";

// ── signing ──────────────────────────────────────────────────────────────────

/// `parse_secrets`: `Err` when an entry is malformed.
pub fn parse_secrets(raw: &str) -> Result<Vec<(String, String)>, &'static str> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((kid, secret)) = part.split_once(':') else {
            return Err("invalid AEIV secret entry (need kid:secret, secret >= 32 chars)");
        };
        let kid_ok = !kid.is_empty()
            && kid.len() <= 32
            && kid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
        if !kid_ok || secret.chars().count() < 32 {
            return Err("invalid AEIV secret entry (need kid:secret, secret >= 32 chars)");
        }
        out.push((kid.to_owned(), secret.to_owned()));
    }
    Ok(out)
}

fn hmac_hex(secret: &str, message: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
    mac.update(message);
    tokens::hex(&mac.finalize().into_bytes())
}

pub fn sign_event(secret: &str, t: i64, raw_body: &str) -> String {
    format!(
        "t={t},v1={}",
        hmac_hex(secret, format!("{t}.{raw_body}").as_bytes())
    )
}

/// `verify_event_signature`.
pub fn verify_event_signature(
    header: Option<&str>,
    raw_body: &[u8],
    secret: Option<&str>,
    now: i64,
    tolerance: i64,
) -> bool {
    let (Some(header), Some(secret)) = (
        header.filter(|h| !h.is_empty()),
        secret.filter(|s| !s.is_empty()),
    ) else {
        return false;
    };
    let mut t_val: Option<i64> = None;
    let mut sigs: Vec<&str> = Vec::new();
    for item in header.split(',') {
        let (k, v) = item.trim().split_once('=').unwrap_or((item.trim(), ""));
        if k == "t" && !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
            t_val = v.parse().ok();
        } else if k == "v1" && !v.is_empty() {
            sigs.push(v);
        }
    }
    let Some(t) = t_val else { return false };
    if sigs.is_empty() || (now - t).abs() > tolerance {
        return false;
    }
    let Ok(body) = std::str::from_utf8(raw_body) else {
        return false;
    };
    let expected = hmac_hex(secret, format!("{t}.{body}").as_bytes());
    sigs.iter()
        .any(|s| tokens::ct_eq(expected.as_bytes(), s.as_bytes()))
}

pub fn sign_pull_request(
    secret: &str,
    t: i64,
    method: &str,
    path_and_query: &str,
    body: &[u8],
) -> String {
    let body_hash = tokens::hex(&Sha256::digest(body));
    let message = format!("{}\n{path_and_query}\n{body_hash}", method.to_uppercase());
    format!(
        "t={t},v1={}",
        hmac_hex(secret, format!("{t}.{message}").as_bytes())
    )
}

pub fn mint_handover_token(claims: &Map<String, Value>, kid: &str, secret: &str) -> String {
    let mut payload = Map::new();
    payload.insert("v".into(), json!(1));
    payload.insert("kid".into(), json!(kid));
    payload.extend(claims.clone());
    let payload =
        URL_SAFE_NO_PAD.encode(crate::pyjson::dumps_compact(&Value::Object(payload)).as_bytes());
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
    mac.update(format!("aeiv-session-v1.{payload}").as_bytes());
    format!(
        "v1.{payload}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}

// ── client ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct AeivError {
    pub status: u16,
    pub code: String,
}

impl std::fmt::Display for AeivError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "aeiv_api_{}_{}", self.status, self.code)
    }
}

fn split_base(base: &str) -> (String, String, String) {
    let base = base.trim_end_matches('/');
    let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
    let (netloc, path) = rest
        .split_once('/')
        .map_or((rest, String::new()), |(n, p)| (n, format!("/{p}")));
    (scheme.to_owned(), netloc.to_owned(), path)
}

async fn call(
    state: &AppState,
    method: &str,
    route: &str,
    query: &[(&str, String)],
    body: &[u8],
) -> Result<Value, AeivError> {
    call_with(&state.settings, method, route, query, body).await
}

/// The signed pull client over the settings alone (so it can be exercised against a local fake AEIV).
async fn call_with(
    settings: &crate::config::Settings,
    method: &str,
    route: &str,
    query: &[(&str, String)],
    body: &[u8],
) -> Result<Value, AeivError> {
    let keys = parse_secrets(&settings.aeiv_api_secrets).map_err(|_| AeivError {
        status: 503,
        code: "not_configured".into(),
    })?;
    let Some((kid, secret)) = keys.first() else {
        return Err(AeivError {
            status: 503,
            code: "not_configured".into(),
        });
    };
    let (scheme, netloc, base_path) = split_base(&settings.aeiv_api_base);
    let mut path = format!("{base_path}{route}");
    if !query.is_empty() {
        let q: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())))
            .finish();
        path = format!("{path}?{q}");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let signature = sign_pull_request(secret, now, method, &path, body);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| AeivError {
            status: 503,
            code: "unreachable".into(),
        })?;
    let mut request = client
        .request(
            method.parse().unwrap_or(reqwest::Method::GET),
            format!("{scheme}://{netloc}{path}"),
        )
        .header("X-BlissWork-Key-Id", kid)
        .header("X-BlissWork-Signature", signature)
        .header("Accept", "application/json");
    if !body.is_empty() {
        request = request
            .header("Content-Type", "application/json")
            .body(body.to_vec());
    }
    let response = request.send().await.map_err(|_| AeivError {
        status: 503,
        code: "unreachable".into(),
    })?;
    let status = response.status().as_u16();
    if status == 404 {
        return Err(AeivError {
            status: 404,
            code: "not_found".into(),
        });
    }
    if status >= 400 {
        let code = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|b| b.get("error").map(bliss_authz::py_str))
            .unwrap_or_default();
        return Err(AeivError { status, code });
    }
    // A 2xx that is not JSON, or not an object, is not an answer (502 `bad_response`), never "nothing".
    let bad = || AeivError {
        status: 502,
        code: "bad_response".into(),
    };
    match response.json::<Value>().await {
        Ok(body) if body.is_object() => Ok(body),
        _ => Err(bad()),
    }
}

/// `aeiv_client.is_configured`: BlissWork holds credentials for AEIV. Without them AEIV cannot have been told about any organization
/// through this integration, so "AEIV could not be asked" is a different situation from "AEIV is down".
pub fn is_configured(state: &AppState) -> bool {
    parse_secrets(&state.settings.aeiv_api_secrets).is_ok_and(|keys| !keys.is_empty())
}

pub async fn get_subscription(state: &AppState, org_ref: &str) -> Result<Option<Value>, AeivError> {
    match call(state, "GET", &format!("/subscriptions/{org_ref}"), &[], b"").await {
        Ok(v) => Ok(v.get("subscription").filter(|s| !s.is_null()).cloned()),
        Err(e) if e.status == 404 => Ok(None),
        Err(e) => Err(e),
    }
}

pub async fn get_events(
    state: &AppState,
    after: Option<&str>,
    org_ref: Option<&str>,
    limit: i64,
) -> Result<Value, AeivError> {
    get_events_with(&state.settings, after, org_ref, limit).await
}

/// One page of the events feed, oldest first. Errors with `502 bad_response` unless the answer is `{"events": [...]}`.
pub async fn get_events_with(
    settings: &crate::config::Settings,
    after: Option<&str>,
    org_ref: Option<&str>,
    limit: i64,
) -> Result<Value, AeivError> {
    let mut q: Vec<(&str, String)> = Vec::new();
    if let Some(a) = after.filter(|a| !a.is_empty()) {
        q.push(("after", a.to_owned()));
    }
    if let Some(o) = org_ref {
        q.push(("organization_ref", o.to_owned()));
    }
    q.push(("limit", limit.clamp(1, 200).to_string()));
    let page = call_with(settings, "GET", "/events", &q, b"").await?;
    // A malformed page is an error, never "no events".
    if !page.get("events").is_some_and(Value::is_array) {
        return Err(AeivError {
            status: 502,
            code: "bad_response".into(),
        });
    }
    Ok(page)
}

/// `get_donation`: AEIV's whole current state of a donation (the shape of a `donation.*` event's `data`), or `None` if AEIV has never seen it.
/// An unavailable or malformed API is NEVER read as "paid" (or as "not paid"): 400/401/429/5xx/unreachable/not-a-snapshot are errors.
pub async fn get_donation(state: &AppState, donation_id: &str) -> Result<Option<Value>, AeivError> {
    get_donation_with(&state.settings, donation_id).await
}

pub async fn get_donation_with(
    settings: &crate::config::Settings,
    donation_id: &str,
) -> Result<Option<Value>, AeivError> {
    let canonical = crate::donation::canonical_uuid(donation_id).ok_or_else(|| AeivError {
        status: 400,
        code: "invalid_donation_id".into(),
    })?;
    let body = match call_with(
        settings,
        "GET",
        &format!("/donations/{canonical}"),
        &[],
        b"",
    )
    .await
    {
        Ok(b) => b,
        Err(e) if e.status == 404 => return Ok(None),
        Err(e) => return Err(e),
    };
    donation_snapshot(&body).map(Some)
}

/// The `donation` object of a `{"object": "donation", "donation": {...}}` answer; anything else is `502 bad_response`.
pub fn donation_snapshot(body: &Value) -> Result<Value, AeivError> {
    match (
        body.get("object").and_then(Value::as_str),
        body.get("donation"),
    ) {
        (Some("donation"), Some(d)) if d.is_object() => Ok(d.clone()),
        _ => Err(AeivError {
            status: 502,
            code: "bad_response".into(),
        }),
    }
}

/// `notify_deleted`: tell AEIV an organization was deleted (used by the purge flow).
pub async fn notify_deleted(state: &AppState, org_ref: &str) -> Result<Value, AeivError> {
    call(
        state,
        "POST",
        &format!("/organizations/{org_ref}/deleted"),
        &[],
        b"{}",
    )
    .await
}

// ── helpers ──────────────────────────────────────────────────────────────────

fn policy(state: &AppState) -> Policy {
    Policy::from_settings(&state.settings)
}

fn get_i64(row: &sqlx::postgres::PgRow, col: &str) -> Result<Option<i64>, sqlx::Error> {
    row.try_get::<Option<i64>, _>(col)
        .or_else(|_| row.try_get::<Option<i32>, _>(col).map(|v| v.map(i64::from)))
}

const ENDED_AEIV: [&str; 3] = ["cancelled", "expired", "deleted"];

// ── notices ──────────────────────────────────────────────────────────────────

pub const ORG_KINDS: [&str; 13] = [
    "TRIAL_STARTED",
    "TRIAL_FINAL_DAY",
    "TRIAL_EXPIRED",
    "PAYMENT_SUCCEEDED",
    "RENEWAL_REMINDER",
    "RENEWAL_DUE",
    "PAYMENT_FAILED",
    "SUSPENDED",
    "DELETION_WARNING",
    "REACTIVATED",
    "CANCELLATION_SCHEDULED",
    "REFUNDED",
    "OVER_LIMIT",
];
pub const PLATFORM_KINDS: [&str; 3] = ["PLATFORM_REFUND", "PLATFORM_CONFLICT", "PLATFORM_ORPHAN"];

async fn claim(tx: &mut Tx, org_id: &str, kind: &str, dedup_key: &str) -> ApiResult<bool> {
    let n = sqlx::query("INSERT INTO billing_notifications (org_id, kind, dedup_key) VALUES ($1::uuid, $2, $3) ON CONFLICT DO NOTHING")
        .bind(org_id)
        .bind(kind)
        .bind(dedup_key.chars().take(200).collect::<String>())
        .execute(tx.conn())
        .await?
        .rows_affected();
    Ok(n == 1)
}

async fn notice_expiry(tx: &mut Tx) -> ApiResult<String> {
    Ok(sqlx::query_scalar(&format!(
        "SELECT {} FROM (SELECT now() + interval '7 days' AS t) c",
        dbx::iso_z("c.t")
    ))
    .fetch_one(tx.conn())
    .await?)
}

/// `notify`: one `billing.notice` per active admin, exactly-once per (org, kind, dedup key). `facts` with null values are dropped.
pub async fn notify(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    kind: &str,
    dedup_key: &str,
    facts: Vec<(&str, Value)>,
) -> ApiResult<bool> {
    if !ORG_KINDS.contains(&kind) {
        return Err(ApiErr::internal_logged(
            "billing notice",
            format!("unknown billing notice kind: {kind}"),
        ));
    }
    let mut recipients: Vec<(String, Option<String>)> = Vec::new();
    for uid in active_admin_ids(tx, org_id).await? {
        dbx::savepoint(tx, "notice_recipient").await?;
        let email = match service::user_dto(state, tx, &uid, false).await {
            Ok(dto) => {
                dbx::release_savepoint(tx, "notice_recipient").await?;
                dto.filter(|d| !d.email.is_empty()).map(|d| d.email)
            }
            Err(e) => {
                tracing::warn!(org_id = org_id, error = %e, "billing_notice_recipient_email_unavailable");
                dbx::rollback_to_savepoint(tx, "notice_recipient").await?;
                None
            }
        };
        recipients.push((uid, email));
    }
    if recipients.is_empty() {
        tracing::warn!(org_id = org_id, kind = kind, "billing_notice_no_recipients");
        return Ok(false);
    }
    if !claim(tx, org_id, kind, dedup_key).await? {
        return Ok(false);
    }
    let org_name: Option<String> = sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid")
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?;
    let expires = notice_expiry(tx).await?;
    for (uid, email) in &recipients {
        let mut payload: Vec<(&str, Value)> = vec![
            ("recipientUserId", json!(uid)),
            ("expiresAt", json!(expires)),
            ("kind", json!(kind)),
            ("orgName", json!(org_name)),
        ];
        payload.extend(
            facts
                .iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (*k, v.clone())),
        );
        if let Some(e) = email {
            payload.push(("recipientEmail", json!(e)));
        }
        enqueue_event(
            tx,
            TOPIC_AUTH,
            org_id,
            &build_event("billing.notice", org_id, payload),
        )
        .await?;
    }
    tracing::info!(
        org_id = org_id,
        kind = kind,
        recipients = recipients.len(),
        "billing_notice_queued"
    );
    Ok(true)
}

/// `notify_platform`: a platform-owner alert to `SUPER_ADMIN_EMAIL` (log-only when unset).
pub async fn notify_platform(
    state: &AppState,
    tx: &mut Tx,
    kind: &str,
    dedup_key: &str,
    org_id: Option<&str>,
    facts: Vec<(&str, Value)>,
) -> ApiResult<bool> {
    if !PLATFORM_KINDS.contains(&kind) {
        return Err(ApiErr::internal_logged(
            "billing platform alert",
            format!("unknown platform alert kind: {kind}"),
        ));
    }
    tracing::error!(kind = kind, org_id = ?org_id, dedup = %dedup_key.chars().take(80).collect::<String>(), "billing_platform_alert");
    let to = &state.settings.super_admin_email;
    if to.is_empty() {
        return Ok(false);
    }
    if let Some(org) = org_id
        && !claim(tx, org, kind, dedup_key).await?
    {
        return Ok(false);
    }
    let oid = org_id.unwrap_or(NIL_ORG);
    let name: Option<String> = match org_id {
        Some(o) => {
            sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid")
                .bind(o)
                .fetch_optional(tx.conn())
                .await?
        }
        None => None,
    };
    let mut payload: Vec<(&str, Value)> = vec![
        ("kind", json!(kind)),
        ("orgName", json!(name)),
        ("recipientEmail", json!(to)),
        ("expiresAt", json!(notice_expiry(tx).await?)),
    ];
    payload.extend(facts.into_iter().filter(|(_, v)| !v.is_null()));
    enqueue_event(
        tx,
        TOPIC_AUTH,
        oid,
        &build_event("billing.notice", oid, payload),
    )
    .await?;
    Ok(true)
}

// ── lifecycle ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub org_id: String,
    pub old: String,
    pub new: String,
}

impl Transition {
    pub fn changed(&self) -> bool {
        self.old != self.new
    }
}

/// `lifecycle.recompute`: derive and store the status from the stored facts and the clock. Idempotent; the caller holds an org (or bypass) scope.
pub async fn recompute(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    trigger: &str,
    event_id: Option<&str>,
) -> ApiResult<Transition> {
    recompute_at(state, tx, org_id, trigger, event_id, None).await
}

/// [`recompute`] as of `at` (epoch seconds) instead of the database clock: the scheduler uses it to record "the last instant before suspension"
/// while AEIV cannot be asked (`lifecycle.recompute(conn, org, now)`).
pub async fn recompute_at(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    trigger: &str,
    event_id: Option<&str>,
    at: Option<f64>,
) -> ApiResult<Transition> {
    let policy = policy(state);
    let row = lock_row(tx, org_id, &policy).await?;
    let now = match at {
        Some(t) => t,
        None => billing::db_now(tx).await?,
    };
    let resolution = resolve(&facts_from_row(&row)?, now, &policy);
    let old: String = row
        .try_get::<Option<String>, _>("subscription_status")?
        .unwrap_or_default();
    let new = resolution.status.as_str();
    let update = format!(
        "UPDATE organization_subscriptions SET subscription_status = $1, \
           suspend_at = CASE WHEN $1 = 'DELETED' THEN NULL ELSE ({ANCHOR_SQL}) + make_interval(hours => $3::int) END, \
           grace_ends_at = CASE WHEN $1 = 'DELETED' THEN NULL ELSE ({ANCHOR_SQL}) + make_interval(hours => $3::int) END, \
           delete_at = CASE WHEN $1 = 'DELETED' THEN NULL ELSE ({ANCHOR_SQL}) + make_interval(days => $4::int) END, updated_at = now() WHERE org_id = $2::uuid"
    );
    sqlx::query(&update)
        .bind(new)
        .bind(org_id)
        .bind(policy.recovery_hours as i32)
        .bind(policy.deletion_days as i32)
        .execute(tx.conn())
        .await?;
    if old != new {
        sqlx::query("INSERT INTO subscription_transitions (org_id, from_status, to_status, trigger, event_id) VALUES ($1::uuid, $2, $3, $4, $5)")
            .bind(org_id)
            .bind(&old)
            .bind(new)
            .bind(trigger)
            .bind(event_id)
            .execute(tx.conn())
            .await?;
        tracing::info!(org_id = org_id, old = %old, new = new, trigger = trigger, "subscription_transition");
        notify_transition(state, tx, org_id, resolution.status).await?;
    }
    sync_deletion_job(tx, org_id, resolution.status).await?;
    billing::refresh_over_limit(tx, org_id, &policy).await?;
    Ok(Transition {
        org_id: org_id.to_owned(),
        old,
        new: new.to_owned(),
    })
}

async fn sync_deletion_job(tx: &mut Tx, org_id: &str, status: Status) -> ApiResult<()> {
    if status.grants_access() {
        sqlx::query("UPDATE organization_deletion_jobs SET status = 'cancelled', cancelled_at = now() WHERE org_id = $1::uuid AND status IN ('scheduled','failed')")
            .bind(org_id)
            .execute(tx.conn())
            .await?;
        return Ok(());
    }
    if matches!(status, Status::Suspended | Status::DeletionPending) {
        sqlx::query(
            "INSERT INTO organization_deletion_jobs (id, org_id, scheduled_at, reason) SELECT $1, org_id, delete_at, 'subscription_unpaid' FROM organization_subscriptions \
             WHERE org_id = $2::uuid AND delete_at IS NOT NULL ON CONFLICT (org_id) WHERE status IN ('scheduled','running','failed') DO UPDATE SET scheduled_at = EXCLUDED.scheduled_at \
             WHERE organization_deletion_jobs.status = 'scheduled'",
        )
        .bind(dbx::new_uuid())
        .bind(org_id)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

async fn notify_transition(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    new: Status,
) -> ApiResult<()> {
    let sql = format!(
        "SELECT {} AS period_end, {} AS trial_ends_at, {} AS suspend_at, {} AS delete_at, member_limit, {} AS anchor FROM organization_subscriptions WHERE org_id = $1::uuid",
        dbx::iso_z("current_period_end"),
        dbx::iso_z("trial_ends_at"),
        dbx::iso_z("suspend_at"),
        dbx::iso_z("delete_at"),
        dbx::isoformat(ANCHOR_SQL)
    );
    let row = sqlx::query(&sql).bind(org_id).fetch_one(tx.conn()).await?;
    let key = row
        .try_get::<Option<String>, _>("anchor")?
        .unwrap_or_else(|| "none".to_owned());
    let facts = || -> Result<Vec<(&'static str, Value)>, sqlx::Error> {
        Ok(vec![
            (
                "periodEnd",
                json!(row.try_get::<Option<String>, _>("period_end")?),
            ),
            (
                "trialEndsAt",
                json!(row.try_get::<Option<String>, _>("trial_ends_at")?),
            ),
            (
                "suspendAt",
                json!(row.try_get::<Option<String>, _>("suspend_at")?),
            ),
            (
                "deleteAt",
                json!(row.try_get::<Option<String>, _>("delete_at")?),
            ),
            ("memberLimit", json!(get_i64(&row, "member_limit")?)),
        ])
    };
    let kind = match new {
        Status::TrialExpired => "TRIAL_EXPIRED",
        Status::RenewalDue => "RENEWAL_REMINDER",
        Status::PaymentPending => "RENEWAL_DUE",
        Status::Suspended => "SUSPENDED",
        Status::DeletionPending => "DELETION_WARNING",
        _ => return Ok(()),
    };
    notify(state, tx, org_id, kind, &key, facts()?).await?;
    Ok(())
}

// ── inbox ────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Outcome {
    pub status: &'static str,
    pub event_type: Option<String>,
    pub org_id: Option<String>,
    pub transition: Option<Transition>,
    pub detail: Option<String>,
}

impl Outcome {
    fn of(status: &'static str) -> Self {
        Self {
            status,
            event_type: None,
            org_id: None,
            transition: None,
            detail: None,
        }
    }
}

fn uuid_or_none(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.hyphenated().to_string())
}

/// `store_event`: true when the row was newly stored (a duplicate event id is a no-op).
pub async fn store_event(tx: &mut Tx, envelope: &Value, signature_status: &str) -> ApiResult<bool> {
    let data = envelope
        .get("data")
        .filter(|d| d.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    let reference = data.get("organization_ref");
    let id = envelope
        .get("id")
        .map(bliss_authz::py_str)
        .unwrap_or_default();
    let version = data.get("version").and_then(Value::as_i64);
    let event_type: String = envelope
        .get("type")
        .map_or_else(|| "unknown".to_owned(), bliss_authz::py_str)
        .chars()
        .take(100)
        .collect();
    let n = sqlx::query(
        "INSERT INTO billing_events (event_id, org_id, organization_ref, aeiv_subscription_id, event_type, version, payload, signature_status) \
         VALUES ($1, $2::uuid, $3, $4, $5, $6, CAST($7 AS jsonb), $8) ON CONFLICT (event_id) DO NOTHING",
    )
    .bind(id)
    .bind(uuid_or_none(reference))
    .bind(reference.filter(|r| !r.is_null()).map(|r| bliss_authz::py_str(r).chars().take(200).collect::<String>()))
    .bind(data.get("aeiv_subscription_id").and_then(Value::as_str))
    .bind(event_type)
    .bind(version)
    .bind(crate::pyjson::dumps_default(envelope))
    .bind(signature_status)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(n == 1)
}

async fn mark(tx: &mut Tx, event_id: &str, status: &str, error: Option<&str>) -> ApiResult<()> {
    sqlx::query("UPDATE billing_events SET processing_status = $1, processed_at = now(), error = $2, next_retry_at = NULL WHERE event_id = $3")
        .bind(status)
        .bind(error)
        .bind(event_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// `process_event`: the inbox absorbs any bug (marks `failed` with a back-off) and reports it as an outcome.
pub async fn process_event(state: &AppState, event_id: &str) -> Outcome {
    let attempt: ApiResult<Outcome> = async {
        if is_donation_event(state, event_id).await? {
            return apply_donation(state, event_id).await;
        }
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let out = apply(state, &mut tx, event_id).await?;
        tx.commit().await?;
        Ok(out)
    }
    .await;
    match attempt {
        Ok(out) => out,
        Err(error) => {
            tracing::error!(event_id = event_id, error = %error, "billing_event_failed");
            let recorded: ApiResult<()> = async {
                let mut tx = dbx::begin_bypass(&state.db).await?;
                sqlx::query(
                    "UPDATE billing_events SET processing_status = 'failed', retry_count = retry_count + 1, error = $1, next_retry_at = now() + make_interval(secs => 240) \
                     WHERE event_id = $2 AND processing_status IN ('received','failed')",
                )
                .bind(format!("{}: {}", "ApiErr", error.message.chars().take(300).collect::<String>()))
                .bind(event_id)
                .execute(tx.conn())
                .await?;
                tx.commit().await?;
                Ok(())
            }
            .await;
            if recorded.is_err() {
                tracing::error!(event_id = event_id, "billing_event_failure_unrecorded");
            }
            Outcome {
                detail: Some("error".to_owned()),
                ..Outcome::of(FAILED)
            }
        }
    }
}

/// `_is_donation_event`: the stored `event_type` starts with `donation.`.
async fn is_donation_event(state: &AppState, event_id: &str) -> ApiResult<bool> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let t: Option<String> =
        sqlx::query_scalar("SELECT event_type FROM billing_events WHERE event_id = $1")
            .bind(event_id)
            .fetch_optional(tx.conn())
            .await?;
    tx.commit().await?;
    Ok(t.is_some_and(|t| t.starts_with("donation.")))
}

/// billing-svc's word for what it did with a snapshot -> the inbox status. A snapshot it cannot apply for a reason that retrying will not change is
/// parked as `conflict` for a person to read; only "billing-svc could not be reached or erred" stays retryable (it errors instead).
pub fn donation_outcome_status(outcome: &str) -> Option<&'static str> {
    Some(match outcome {
        "applied" | "unchanged" => PROCESSED,
        "stale" => STALE,
        "orphaned" => ORPHANED,
        "mismatch" | "invalid" => CONFLICT,
        _ => return None,
    })
}

/// A `donation.*` event: donations are a separate business process from subscriptions, so the event never touches the subscription state machine.
/// The stored envelope is handed to billing-svc, which owns the donation rows and applies the snapshot by version. The event is marked done only
/// AFTER billing-svc answers, so a billing-svc outage leaves it `received`/`failed` and the worker retries it ([`process_event`] records the failure).
async fn apply_donation(state: &AppState, event_id: &str) -> ApiResult<Outcome> {
    let row = {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let r = sqlx::query("SELECT payload::text AS payload, processing_status FROM billing_events WHERE event_id = $1")
            .bind(event_id)
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        r
    };
    let Some(row) = row else {
        return Ok(Outcome {
            detail: Some("missing".into()),
            ..Outcome::of(FAILED)
        });
    };
    let status: String = row.try_get("processing_status")?;
    if let Some(done) = [PROCESSED, STALE, CONFLICT, ORPHANED]
        .into_iter()
        .find(|s| *s == status)
    {
        return Ok(Outcome {
            detail: Some("already_done".into()),
            ..Outcome::of(done)
        });
    }
    let payload: Value = serde_json::from_str(&row.try_get::<String, _>("payload")?)
        .map_err(|_| ApiErr::internal())?;
    let etype = payload
        .get("type")
        .map(|v| {
            if v.is_null() {
                "None".to_owned()
            } else {
                bliss_authz::py_str(v)
            }
        })
        .unwrap_or_default();
    let data = payload.get("data").filter(|d| d.is_object());
    let (true, Some(data)) = (crate::donation::EVENT_TYPES.contains(&etype.as_str()), data) else {
        // AEIV does not emit donation.failed (a failed attempt is not final) and we implement exactly the four contract types;
        // anything else is recorded and left alone, never guessed at.
        let short: String = etype.chars().take(60).collect();
        let mut tx = dbx::begin_bypass(&state.db).await?;
        mark(
            &mut tx,
            event_id,
            CONFLICT,
            Some(&format!("unsupported donation event: {short}")),
        )
        .await?;
        tx.commit().await?;
        tracing::error!(event_id = event_id, r#type = %short, "billing_donation_event_unsupported");
        return Ok(Outcome {
            event_type: Some(etype),
            detail: Some("unsupported".into()),
            ..Outcome::of(CONFLICT)
        });
    };
    let outcome = crate::billing_svc::apply_snapshot(
        &state.settings,
        "event",
        data,
        Some(event_id),
        Some(&etype),
    )
    .await
    .map_err(|e| ApiErr::new(502, e.to_string()))?;
    // A word we do not know is a billing-svc/auth-svc version skew: retry, do not guess.
    let Some(new_status) = donation_outcome_status(&outcome) else {
        let short: String = outcome.chars().take(40).collect();
        return Err(ApiErr::new(
            500,
            format!(
                "unknown billing-svc outcome {}",
                bliss_authz::py_repr(&json!(short))
            ),
        ));
    };
    let note = (new_status != PROCESSED).then(|| format!("billing-svc: {outcome}"));
    let mut tx = dbx::begin_bypass(&state.db).await?;
    mark(&mut tx, event_id, new_status, note.as_deref()).await?;
    tx.commit().await?;
    if new_status == CONFLICT || new_status == ORPHANED {
        tracing::error!(event_id = event_id, outcome = %outcome, "billing_donation_event_unapplied");
    }
    Ok(Outcome {
        event_type: Some(etype),
        detail: Some(outcome),
        ..Outcome::of(new_status)
    })
}

#[allow(clippy::too_many_lines)]
async fn apply(state: &AppState, tx: &mut Tx, event_id: &str) -> ApiResult<Outcome> {
    let row = sqlx::query("SELECT processing_status, payload::text AS payload FROM billing_events WHERE event_id = $1 FOR UPDATE").bind(event_id).fetch_optional(tx.conn()).await?;
    let Some(row) = row else {
        return Ok(Outcome {
            detail: Some("missing".into()),
            ..Outcome::of(FAILED)
        });
    };
    let status: String = row.try_get("processing_status")?;
    if let Some(done) = [PROCESSED, STALE, CONFLICT, ORPHANED]
        .into_iter()
        .find(|s| *s == status)
    {
        return Ok(Outcome {
            detail: Some("already_done".into()),
            ..Outcome::of(done)
        });
    }
    let payload: Value = serde_json::from_str(&row.try_get::<String, _>("payload")?)
        .map_err(|_| ApiErr::internal())?;
    let etype = payload
        .get("type")
        .map(bliss_authz::py_str)
        .unwrap_or_default();
    let data = payload
        .get("data")
        .filter(|d| d.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    let org_ref = data.get("organization_ref");
    let org_id = uuid_or_none(org_ref);
    let exists = match &org_id {
        Some(o) => sqlx::query_scalar::<_, i32>(
            "SELECT 1 FROM orgs WHERE id = $1::uuid AND deleted_at IS NULL",
        )
        .bind(o)
        .fetch_optional(tx.conn())
        .await?
        .is_some(),
        None => false,
    };
    let make = |status: &'static str, org: Option<&String>| Outcome {
        status,
        event_type: Some(etype.clone()),
        org_id: org.cloned(),
        transition: None,
        detail: None,
    };
    let Some(org_id) = org_id.filter(|_| exists) else {
        mark(tx, event_id, ORPHANED, Some("unknown organization")).await?;
        let reference: String = org_ref
            .map(bliss_authz::py_str)
            .unwrap_or_default()
            .chars()
            .take(64)
            .collect();
        tracing::error!(event_id = event_id, reference = %reference, "billing_event_orphaned");
        notify_platform(
            state,
            tx,
            "PLATFORM_ORPHAN",
            event_id,
            None,
            vec![("reference", json!(reference)), ("eventType", json!(etype))],
        )
        .await?;
        return Ok(make(ORPHANED, None));
    };
    dbx::set_org_guc(tx, dbx::parse_uuid(&org_id)?).await?;
    let policy = policy(state);
    let sub = lock_row(tx, &org_id, &policy).await?;
    let version = data.get("version").and_then(Value::as_i64);
    let sub_id = data
        .get("aeiv_subscription_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let (Some(version), Some(sub_id)) = (version, sub_id) else {
        mark(tx, event_id, FAILED, Some("malformed event data")).await?;
        return Ok(Outcome {
            detail: Some("malformed".into()),
            ..make(FAILED, Some(&org_id))
        });
    };
    // An organization on a LIVE complimentary grant is never overwritten by an event: the owner-authorized grant stands, a paid subscription only
    // takes over once the grant has ended or been revoked. Asks the resolver (revoking sets the period end to the revocation time).
    if let Some(grant) = sub.try_get::<Option<String>, _>("complimentary_grant_id")? {
        let now = billing::db_now(tx).await?;
        if resolve(&facts_from_row(&sub)?, now, &policy).status == Status::Active {
            mark(
                tx,
                event_id,
                CONFLICT,
                Some(&format!("complimentary grant {grant} is live")),
            )
            .await?;
            tracing::error!(org_id = %org_id, event_id = event_id, incoming = sub_id, "billing_event_blocked_by_complimentary");
            notify_platform(
                state,
                tx,
                "PLATFORM_CONFLICT",
                event_id,
                Some(&org_id),
                vec![
                    (
                        "storedSubscription",
                        json!(format!("complimentary:{grant}")),
                    ),
                    ("incomingSubscription", json!(sub_id)),
                ],
            )
            .await?;
            return Ok(make(CONFLICT, Some(&org_id)));
        }
    }
    let stored_sub: Option<String> = sub.try_get("aeiv_subscription_id")?;
    let last_version = get_i64(&sub, "last_event_version")?.unwrap_or(0);
    let stored_status: Option<String> = sub.try_get("aeiv_status")?;
    let grants: bool = sub
        .try_get::<Option<bool>, _>("grants_access")?
        .unwrap_or(false);
    let before_cancel: bool = sub
        .try_get::<Option<bool>, _>("cancel_at_period_end")?
        .unwrap_or(false);
    let before_over: bool = sub
        .try_get::<Option<bool>, _>("over_limit")?
        .unwrap_or(false);
    match &stored_sub {
        Some(stored) if !stored.is_empty() && stored != sub_id => {
            let live = grants
                && !stored_status
                    .as_deref()
                    .is_some_and(|s| ENDED_AEIV.contains(&s));
            if live {
                mark(
                    tx,
                    event_id,
                    CONFLICT,
                    Some(&format!("live subscription {stored} != {sub_id}")),
                )
                .await?;
                tracing::error!(org_id = %org_id, event_id = event_id, stored = %stored, incoming = sub_id, "billing_subscription_conflict");
                notify_platform(
                    state,
                    tx,
                    "PLATFORM_CONFLICT",
                    event_id,
                    Some(&org_id),
                    vec![
                        ("storedSubscription", json!(stored)),
                        ("incomingSubscription", json!(sub_id)),
                    ],
                )
                .await?;
                return Ok(make(CONFLICT, Some(&org_id)));
            }
            // A different subscription replaces an ended one: its version counter restarts, so the staleness
            // check below (which uses `last_version`) deliberately does not apply on this path.
        }
        _ => {
            if version <= last_version {
                mark(
                    tx,
                    event_id,
                    STALE,
                    Some(&format!("version {version} <= {last_version}")),
                )
                .await?;
                return Ok(make(STALE, Some(&org_id)));
            }
        }
    }
    let refund = data
        .get("refund")
        .filter(|r| r.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    if etype == "subscription.refunded" {
        sqlx::query("UPDATE organization_subscriptions SET last_event_id = $1, last_event_version = $2, updated_at = now() WHERE org_id = $3::uuid AND aeiv_subscription_id = $4")
            .bind(event_id)
            .bind(version)
            .bind(&org_id)
            .bind(sub_id)
            .execute(tx.conn())
            .await?;
        mark(tx, event_id, PROCESSED, None).await?;
        tracing::error!(org_id = %org_id, event_id = event_id, "billing_refund_recorded");
        let facts = vec![
            (
                "refundedMinor",
                refund.get("refunded_minor").cloned().unwrap_or(Value::Null),
            ),
            (
                "currency",
                refund.get("currency").cloned().unwrap_or(Value::Null),
            ),
        ];
        notify(state, tx, &org_id, "REFUNDED", event_id, facts.clone()).await?;
        notify_platform(state, tx, "PLATFORM_REFUND", event_id, Some(&org_id), facts).await?;
        return Ok(make(PROCESSED, Some(&org_id)));
    }
    let status_val: Value = if etype == "subscription.deleted" {
        json!("deleted")
    } else {
        data.get("status").cloned().unwrap_or(Value::Null)
    };
    let grants_new = etype != "subscription.deleted"
        && data.get("grants_access").is_some_and(bliss_authz::truthy);
    let qty = data
        .get("quantity")
        .and_then(Value::as_i64)
        .filter(|q| *q >= 0);
    let pay = data
        .get("payment")
        .filter(|p| p.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    let s = |k: &str| data.get(k).and_then(Value::as_str).map(str::to_owned);
    // A real subscription takes over from a grant that has ended: the grant is history, no longer the org's entitlement.
    if let Some(grant) = sub.try_get::<Option<String>, _>("complimentary_grant_id")? {
        sqlx::query("UPDATE complimentary_grants SET status = 'expired' WHERE id = $1::uuid AND status = 'active'")
            .bind(grant)
            .execute(tx.conn())
            .await?;
    }
    sqlx::query(
        "UPDATE organization_subscriptions SET complimentary_grant_id = NULL, aeiv_customer_id = $1, aeiv_subscription_id = $2, plan_type = $3, aeiv_status = $4, grants_access = $5, \
         member_limit = COALESCE($6, member_limit), current_period_start = $7::timestamptz, current_period_end = $8::timestamptz, next_billing_date = $9::timestamptz, \
         cancel_at_period_end = $10, last_payment_reference = COALESCE($11, last_payment_reference), last_event_id = $12, last_event_version = $13, updated_at = now() \
         WHERE org_id = $14::uuid",
    )
    .bind(s("aeiv_customer_id"))
    .bind(sub_id)
    .bind(s("plan_type"))
    .bind(status_val.as_str())
    .bind(grants_new)
    .bind(qty.map(|q| q as i32))
    .bind(s("period_start"))
    .bind(s("period_end"))
    .bind(s("next_billing_date"))
    .bind(data.get("cancel_at_period_end").is_some_and(bliss_authz::truthy))
    .bind(pay.get("reference").and_then(Value::as_str))
    .bind(event_id)
    .bind(version)
    .bind(&org_id)
    .execute(tx.conn())
    .await?;
    let transition = recompute(
        state,
        tx,
        &org_id,
        if etype.is_empty() { "event" } else { &etype },
        Some(event_id),
    )
    .await?;
    event_notices(
        state,
        tx,
        &org_id,
        &etype,
        event_id,
        &data,
        before_cancel,
        before_over,
        &pay,
    )
    .await?;
    mark(tx, event_id, PROCESSED, None).await?;
    Ok(Outcome {
        transition: Some(transition),
        ..make(PROCESSED, Some(&org_id))
    })
}

#[allow(clippy::too_many_arguments)]
async fn event_notices(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    etype: &str,
    event_id: &str,
    data: &Value,
    before_cancel: bool,
    before_over: bool,
    pay: &Value,
) -> ApiResult<()> {
    let facts = |extra: Vec<(&'static str, Value)>| -> Vec<(&'static str, Value)> {
        let mut v = vec![
            (
                "periodEnd",
                data.get("period_end").cloned().unwrap_or(Value::Null),
            ),
            (
                "memberLimit",
                data.get("quantity").cloned().unwrap_or(Value::Null),
            ),
            (
                "planType",
                data.get("plan_type").cloned().unwrap_or(Value::Null),
            ),
        ];
        v.extend(extra);
        v
    };
    match etype {
        "subscription.activated" | "subscription.renewed" => {
            let extra = vec![
                ("renewal", json!(etype == "subscription.renewed")),
                (
                    "invoice",
                    pay.get("invoice_number").cloned().unwrap_or(Value::Null),
                ),
            ];
            notify(
                state,
                tx,
                org_id,
                "PAYMENT_SUCCEEDED",
                event_id,
                facts(extra),
            )
            .await?;
        }
        "subscription.payment_failed" => {
            notify(
                state,
                tx,
                org_id,
                "PAYMENT_FAILED",
                event_id,
                facts(vec![(
                    "aeivStatus",
                    data.get("status").cloned().unwrap_or(Value::Null),
                )]),
            )
            .await?;
        }
        "subscription.reactivated" => {
            notify(state, tx, org_id, "REACTIVATED", event_id, facts(vec![])).await?;
        }
        _ => {}
    }
    if data
        .get("cancel_at_period_end")
        .is_some_and(bliss_authz::truthy)
        && !before_cancel
        && (etype == "subscription.updated" || etype == "subscription.cancelled")
    {
        notify(
            state,
            tx,
            org_id,
            "CANCELLATION_SCHEDULED",
            event_id,
            facts(vec![]),
        )
        .await?;
    }
    let row = lock_row(tx, org_id, &policy(state)).await?;
    let over: bool = row
        .try_get::<Option<bool>, _>("over_limit")?
        .unwrap_or(false);
    if over && !before_over {
        notify(
            state,
            tx,
            org_id,
            "OVER_LIMIT",
            event_id,
            vec![("memberLimit", json!(get_i64(&row, "member_limit")?))],
        )
        .await?;
    }
    Ok(())
}

/// `process_pending`: retry inbox rows stuck in received/failed (back-off respected). Returns how many were attempted.
pub async fn process_pending(state: &AppState, limit: i64) -> ApiResult<usize> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT event_id FROM billing_events WHERE processing_status IN ('received','failed') AND (next_retry_at IS NULL OR next_retry_at <= now()) ORDER BY event_id LIMIT $1",
    )
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    tx.commit().await?;
    for id in &ids {
        if process_event(state, id).await.status == FAILED {
            backoff(state, id).await?;
        }
    }
    Ok(ids.len())
}

async fn backoff(state: &AppState, event_id: &str) -> ApiResult<()> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rc: Option<i32> =
        sqlx::query_scalar("SELECT retry_count FROM billing_events WHERE event_id = $1")
            .bind(event_id)
            .fetch_optional(tx.conn())
            .await?;
    let rc = i64::from(rc.unwrap_or(1).max(1));
    let secs = (30i64 * (1i64 << rc.min(7))).min(3600);
    sqlx::query("UPDATE billing_events SET next_retry_at = now() + make_interval(secs => $1::float8) WHERE event_id = $2 AND processing_status = 'failed'").bind(secs as f64).bind(event_id).execute(tx.conn()).await?;
    tx.commit().await?;
    if rc >= 5 {
        tracing::error!(event_id = event_id, retry_count = rc, "billing_event_stuck");
    }
    Ok(())
}

// ── reconcile ────────────────────────────────────────────────────────────────

/// `pull_snapshot`: one signed pull of AEIV's snapshot for an org, applied through the webhook path.
pub async fn pull_snapshot(state: &AppState, org_id: &str) -> Result<Option<Outcome>, AeivError> {
    let internal = |e: ApiErr| AeivError {
        status: 500,
        code: e.message,
    };
    let Some(snap) = get_subscription(state, org_id).await? else {
        return Ok(None);
    };
    let (Some(sub), Some(version)) = (
        snap.get("aeiv_subscription_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty()),
        snap.get("version").and_then(Value::as_i64),
    ) else {
        return Ok(None);
    };
    let id = format!("snap_{sub}_{version}");
    let mut tx = dbx::begin_bypass(&state.db).await.map_err(internal)?;
    let created: String = sqlx::query_scalar(
        "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') || '+00:00'",
    )
    .fetch_one(tx.conn())
    .await
    .map_err(|e| internal(e.into()))?;
    let envelope = json!({"id": id, "type": "subscription.updated", "api_version": "1", "created_at": created, "data": snap});
    store_event(&mut tx, &envelope, "pulled")
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(|e| internal(e.into()))?;
    Ok(Some(process_event(state, &id).await))
}

// ── scheduler ────────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct TickResult {
    pub checked: usize,
    pub transitions: Vec<Transition>,
    /// Suspension postponed (AEIV unreachable).
    pub held_back: Vec<String>,
    pub trial_notices: usize,
    /// Live grants this tick confirmed stay ACTIVE.
    pub complimentary_protected: usize,
    pub errors: usize,
}

const EXPIRED: [Status; 4] = [
    Status::TrialExpired,
    Status::Cancelled,
    Status::PaymentPending,
    Status::PastDue,
];

fn lapsed(s: Status) -> bool {
    EXPIRED.contains(&s)
        || matches!(
            s,
            Status::Suspended | Status::DeletionPending | Status::Deleted
        )
}

impl TickResult {
    /// What the tick did, for the run ledger / logs. Derived from the transitions themselves, so it cannot drift from what was written.
    /// Key order is the legacy dict's.
    pub fn counts(&self) -> serde_json::Map<String, Value> {
        let (mut expirations, mut suspensions, mut deletions, mut reactivations) = (0, 0, 0, 0);
        for t in &self.transitions {
            let (Some(new), Some(old)) = (Status::parse(&t.new), Status::parse(&t.old)) else {
                continue;
            };
            if EXPIRED.contains(&new) {
                expirations += 1;
            } else if new == Status::Suspended {
                suspensions += 1;
            } else if new == Status::DeletionPending {
                deletions += 1; // only SCHEDULES (organization_deletion_jobs); never deletes
            } else if lapsed(old)
                && matches!(
                    new,
                    Status::Active | Status::TrialActive | Status::RenewalDue
                )
            {
                reactivations += 1;
            }
        }
        let mut m = serde_json::Map::new();
        for (k, v) in [
            ("inspected", self.checked),
            ("updated", self.transitions.len()),
            ("expirations", expirations),
            ("suspensions", suspensions),
            ("deletions_scheduled", deletions),
            ("reactivations", reactivations),
            ("held_back", self.held_back.len()),
            ("trial_notices", self.trial_notices),
            ("complimentary_protected", self.complimentary_protected),
            ("errors", self.errors),
        ] {
            m.insert(k.to_owned(), json!(v));
        }
        m
    }
}

async fn recompute_own_tx(
    state: &AppState,
    org_id: &str,
    result: &mut TickResult,
    at: Option<f64>,
) -> ApiResult<()> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let t = recompute_at(state, &mut tx, org_id, "schedule", None, at).await?;
    tx.commit().await?;
    if t.changed() {
        result.transitions.push(t);
    }
    Ok(())
}

async fn tick_one(state: &AppState, org_id: &str, result: &mut TickResult) -> ApiResult<()> {
    let policy = policy(state);
    let (predicted, old, grant, suspend_at, now) = {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let row = sqlx::query(billing::SELECT_SUBSCRIPTION)
            .bind(org_id)
            .fetch_optional(tx.conn())
            .await?;
        let Some(row) = row else { return Ok(()) };
        let now = billing::db_now(&mut tx).await?;
        let resolution = resolve(&facts_from_row(&row)?, now, &policy);
        let old: String = row
            .try_get::<Option<String>, _>("subscription_status")?
            .unwrap_or_default();
        let grant: Option<String> = row.try_get("complimentary_grant_id")?;
        tx.commit().await?;
        (resolution.status, old, grant, resolution.suspend_at, now)
    };
    if grant.is_some() && predicted == Status::Active {
        result.complimentary_protected += 1; // the grant, not the lapsed trial, decides (see `billing::resolve`)
    }
    if predicted.as_str() == old {
        return recompute_own_tx(state, org_id, result, None).await; // dates may still need refreshing
    }
    let old_blocked = matches!(old.as_str(), "SUSPENDED" | "DELETION_PENDING" | "DELETED");
    // A complimentary grant was never billed by AEIV, so there is no renewal that "may have slipped past us" to ask about; the grant's own end date
    // is final. Nor is there one to ask about while BlissWork holds no AEIV credentials: no hand-over can have been minted, so AEIV cannot know the
    // organization. (Once credentials are configured, an unreachable AEIV holds suspension back again, as before.)
    let ask_aeiv = grant.is_none() && is_configured(state);
    if predicted == Status::Suspended && !old_blocked && ask_aeiv {
        // Did a renewal slip past us? If AEIV cannot be asked, do NOT suspend this tick.
        if let Err(e) = pull_snapshot(state, org_id).await {
            tracing::error!(
                org_id = org_id,
                status = e.status,
                "billing_suspend_held_back"
            );
            result.held_back.push(org_id.to_owned());
            // Hold back the SUSPENSION, not the truth: an ended trial/period must not stay stored as ACTIVE meanwhile. Record the state as of the
            // last instant before suspension (the recovery state, access intact); the next tick that can ask AEIV does the rest.
            if let Some(before) = suspend_at {
                return recompute_own_tx(
                    state,
                    org_id,
                    result,
                    Some(held_back_instant(now, before)),
                )
                .await;
            }
            return Ok(());
        }
    }
    recompute_own_tx(state, org_id, result, None).await
}

/// `min(now, suspend_at - 1 s)`: the last instant before suspension.
pub fn held_back_instant(now: f64, suspend_at: f64) -> f64 {
    now.min(suspend_at - 1.0)
}

/// `scheduler._with_retry`: bounded retry (3 attempts, 0.5 s then 1 s) for TRANSIENT database trouble. Each attempt is a whole transaction, so a
/// failed one has left nothing behind. DIFFERENCE: the Rust error type cannot tell a dropped connection from other internal failures, so any
/// internal (500) failure is retried.
async fn tick_one_with_retry(
    state: &AppState,
    org_id: &str,
    result: &mut TickResult,
) -> ApiResult<()> {
    const ATTEMPTS: u32 = 3;
    let mut attempt = 0;
    loop {
        match tick_one(state, org_id, result).await {
            Err(e) if e.status == 500 && attempt + 1 < ATTEMPTS => {
                tokio::time::sleep(std::time::Duration::from_millis(500 * (1u64 << attempt))).await;
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// `trial_notices`: `TRIAL_STARTED` once per trial, `TRIAL_FINAL_DAY` in the last 24 h.
pub async fn trial_notices(state: &AppState) -> ApiResult<usize> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let rows = sqlx::query(&format!(
        "SELECT s.org_id::text AS org_id, {} AS ends_z, {} AS ends_iso, member_limit, (now() >= s.trial_ends_at - interval '24 hours' AND now() < s.trial_ends_at) AS final_day \
           FROM organization_subscriptions s JOIN orgs o ON o.id = s.org_id AND o.deleted_at IS NULL \
          WHERE s.subscription_status = 'TRIAL_ACTIVE' AND s.aeiv_subscription_id IS NULL ORDER BY s.org_id LIMIT 2000",
        dbx::iso_z("s.trial_ends_at"),
        dbx::isoformat("s.trial_ends_at")
    ))
    .fetch_all(tx.conn())
    .await?;
    tx.commit().await?;
    let mut sent = 0;
    for r in &rows {
        let org_id: String = r.try_get("org_id")?;
        let one: ApiResult<usize> = async {
            let mut tx = dbx::begin_bypass(&state.db).await?;
            let (ends_z, ends_iso): (Option<String>, Option<String>) =
                (r.try_get("ends_z")?, r.try_get("ends_iso")?);
            let limit = get_i64(r, "member_limit")?;
            let mut n = 0;
            if notify(
                state,
                &mut tx,
                &org_id,
                "TRIAL_STARTED",
                "trial",
                vec![
                    ("trialEndsAt", json!(ends_z)),
                    ("memberLimit", json!(limit)),
                ],
            )
            .await?
            {
                n += 1;
            }
            if r.try_get::<bool, _>("final_day")?
                && notify(
                    state,
                    &mut tx,
                    &org_id,
                    "TRIAL_FINAL_DAY",
                    ends_iso.as_deref().unwrap_or("none"),
                    vec![
                        ("trialEndsAt", json!(ends_z)),
                        ("memberLimit", json!(limit)),
                    ],
                )
                .await?
            {
                n += 1;
            }
            tx.commit().await?;
            Ok(n)
        }
        .await;
        match one {
            Ok(n) => sent += n,
            Err(e) => tracing::error!(org_id = %org_id, error = %e, "billing_trial_notice_failed"),
        }
    }
    Ok(sent)
}

/// `scheduler.tick`: apply every time-driven transition that has come due.
pub async fn tick(state: &AppState, limit: i64) -> ApiResult<TickResult> {
    let policy = policy(state);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let org_ids: Vec<String> = sqlx::query_scalar("SELECT s.org_id::text FROM organization_subscriptions s JOIN orgs o ON o.id = s.org_id AND o.deleted_at IS NULL WHERE s.subscription_status <> 'DELETED' \
         AND (s.complimentary_grant_id IS NOT NULL \
              OR COALESCE(CASE WHEN s.aeiv_subscription_id IS NOT NULL THEN s.current_period_end END, s.trial_ends_at) <= now() + make_interval(days => $1::int, hours => 1)) \
         ORDER BY s.org_id LIMIT $2")
    .bind(policy.renewal_reminder_days as i32)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    tx.commit().await?;
    let mut result = TickResult::default();
    for org in &org_ids {
        result.checked += 1;
        if let Err(e) = tick_one_with_retry(state, org, &mut result).await {
            result.errors += 1; // its own transaction rolled back; the next run picks it up again
            tracing::error!(org_id = %org, error = %e, "billing_tick_org_failed");
        }
    }
    result.trial_notices = trial_notices(state).await.unwrap_or(0);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn secrets_parse_and_reject() {
        assert_eq!(
            parse_secrets(&format!("k1:{SECRET}, k2:{SECRET}"))
                .expect("ok")
                .len(),
            2
        );
        assert!(parse_secrets("k1:short").is_err());
        assert!(parse_secrets(&format!("bad kid:{SECRET}")).is_err());
        assert!(parse_secrets("").expect("empty").is_empty());
    }

    #[test]
    fn event_signature_round_trip_tolerance_and_tamper() {
        let body = r#"{"id":"e1"}"#;
        let header = sign_event(SECRET, 1_000, body);
        assert!(verify_event_signature(
            Some(&header),
            body.as_bytes(),
            Some(SECRET),
            1_100,
            300
        ));
        assert!(
            !verify_event_signature(Some(&header), body.as_bytes(), Some(SECRET), 1_400, 300),
            "outside tolerance"
        );
        assert!(
            !verify_event_signature(Some(&header), b"{}", Some(SECRET), 1_000, 300),
            "tampered body"
        );
        assert!(!verify_event_signature(
            None,
            body.as_bytes(),
            Some(SECRET),
            1_000,
            300
        ));
        let multi = format!(
            "t=1000,v1=deadbeef,{}",
            header.split(',').nth(1).expect("v1")
        );
        assert!(
            verify_event_signature(Some(&multi), body.as_bytes(), Some(SECRET), 1_000, 300),
            "any v1 may match"
        );
    }

    #[test]
    fn handover_token_shape() {
        let mut claims = Map::new();
        claims.insert("purpose".into(), json!("checkout"));
        let token = mint_handover_token(&claims, "k1", SECRET);
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!((parts.len(), parts[0]), (3, "v1"));
        let payload: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).expect("b64")).expect("json");
        assert_eq!(
            (
                payload["v"].clone(),
                payload["kid"].clone(),
                payload["purpose"].clone()
            ),
            (json!(1), json!("k1"), json!("checkout"))
        );
    }

    #[test]
    fn pull_signature_covers_method_path_and_body_hash() {
        let a = sign_pull_request(SECRET, 5, "get", "/events?limit=100", b"");
        assert_eq!(
            a,
            sign_pull_request(SECRET, 5, "GET", "/events?limit=100", b"")
        );
        assert_ne!(
            a,
            sign_pull_request(SECRET, 5, "GET", "/events?limit=101", b"")
        );
    }

    #[test]
    fn base_url_split() {
        assert_eq!(
            split_base("https://x.example/billing/api/integrations/blisswork/"),
            (
                "https".into(),
                "x.example".into(),
                "/billing/api/integrations/blisswork".into()
            )
        );
    }

    // ── complimentary / donation / feed additions ──────────────────────────────

    fn settings_with(base: &str, secrets: &str) -> crate::config::Settings {
        crate::config::Settings::from_env(&bliss_config::Env::from_pairs([
            ("TB_ENV", "development"),
            ("AEIV_API_BASE", base),
            ("AEIV_API_SECRETS", secrets),
        ]))
        .expect("settings")
    }

    /// A local AEIV that VERIFIES the pull signature over the exact method, path+query and sha256(body), as the legacy simulator does.
    async fn fake_aeiv() -> String {
        use axum::Router;
        use axum::extract::{OriginalUri, Path};
        use axum::http::{HeaderMap, StatusCode};
        use axum::routing::get;
        fn signed(h: &HeaderMap, uri: &axum::http::Uri) -> bool {
            let sig = h
                .get("x-blisswork-signature")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let kid = h
                .get("x-blisswork-key-id")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let t: i64 = sig
                .split(',')
                .find_map(|p| p.strip_prefix("t="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let pq = uri.path_and_query().map_or("", |p| p.as_str());
            kid == "k1" && sig == sign_pull_request(SECRET, t, "GET", pq, b"")
        }
        let app = Router::new()
            .route(
                "/api/events",
                get(|h: HeaderMap, OriginalUri(uri): OriginalUri| async move {
                    if !signed(&h, &uri) {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "unauthorized"})));
                    }
                    let q = uri.query().unwrap_or("");
                    if q.contains("after=evt_bad") {
                        return (StatusCode::BAD_REQUEST, axum::Json(json!({"error": "invalid_cursor"})));
                    }
                    if q.contains("after=evt_empty") {
                        return (StatusCode::OK, axum::Json(json!({"events": "nope"})));
                    }
                    (StatusCode::OK, axum::Json(json!({"events": [{"id": "evt_01J8Z3TESTVEC7R0000000000Q"}], "next_cursor": "evt_01J8Z3TESTVEC7R0000000000Q", "has_more": false})))
                }),
            )
            .route(
                "/api/donations/{id}",
                get(|h: HeaderMap, OriginalUri(uri): OriginalUri, Path(id): Path<String>| async move {
                    if !signed(&h, &uri) {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "unauthorized"})));
                    }
                    match id.as_str() {
                        "018f3b1e-7c3a-7b3e-8a11-0123456789ab" => (StatusCode::OK, axum::Json(json!({"object": "donation", "as_of": "x", "donation": {"donation_id": id, "status": "paid", "version": 1}}))),
                        "018f3b1e-7c3a-7b3e-8a11-000000000401" => (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "forced"}))),
                        "018f3b1e-7c3a-7b3e-8a11-000000000429" => (StatusCode::TOO_MANY_REQUESTS, axum::Json(json!({"error": "forced"}))),
                        "018f3b1e-7c3a-7b3e-8a11-000000000503" => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({"error": "forced"}))),
                        "018f3b1e-7c3a-7b3e-8a11-000000000502" => (StatusCode::OK, axum::Json(json!({"object": "subscription", "donation": null}))),
                        _ => (StatusCode::NOT_FOUND, axum::Json(json!({"error": "not_found"}))),
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/api")
    }

    #[tokio::test]
    async fn the_pull_request_is_signed_over_method_path_and_empty_body_and_returns_the_snapshot() {
        let base = fake_aeiv().await;
        let s = settings_with(&base, &format!("k1:{SECRET}"));
        let snap = get_donation_with(&s, "018f3b1e-7c3a-7b3e-8a11-0123456789ab")
            .await
            .expect("ok")
            .expect("snapshot");
        assert_eq!(
            (snap["status"].clone(), snap["version"].clone()),
            (json!("paid"), json!(1))
        );
        // The id is canonicalised before it reaches the network (upper case and braces become the hyphenated lower-case form).
        let again = get_donation_with(&s, "{018F3B1E-7C3A-7B3E-8A11-0123456789AB}")
            .await
            .expect("ok");
        assert!(again.is_some());
        // Unsigned / wrongly keyed: the fake answers 401, which is an error, never an empty answer.
        let bad = settings_with(&base, &format!("k1:{}", "z".repeat(32)));
        assert_eq!(
            get_donation_with(&bad, "018f3b1e-7c3a-7b3e-8a11-0123456789ab")
                .await
                .unwrap_err()
                .status,
            401
        );
    }

    #[tokio::test]
    async fn an_unknown_donation_is_none_and_unavailable_apis_are_errors_never_a_payment_state() {
        let base = fake_aeiv().await;
        let s = settings_with(&base, &format!("k1:{SECRET}"));
        assert_eq!(
            get_donation_with(&s, "018f3b1e-7c3a-7b3e-8a11-0000000000ff")
                .await
                .expect("404 is None"),
            None
        );
        for (id, status) in [("401", 401), ("429", 429), ("503", 503)] {
            let e = get_donation_with(&s, &format!("018f3b1e-7c3a-7b3e-8a11-000000000{id}"))
                .await
                .unwrap_err();
            assert_eq!(e.status, status, "{id}");
        }
        let e = get_donation_with(&s, "018f3b1e-7c3a-7b3e-8a11-000000000502")
            .await
            .unwrap_err();
        assert_eq!(
            (e.status, e.code.as_str()),
            (502, "bad_response"),
            "not a donation snapshot"
        );
        // Unreachable, unconfigured.
        let down = settings_with("http://127.0.0.1:9/api", &format!("k1:{SECRET}"));
        let e = get_donation_with(&down, "018f3b1e-7c3a-7b3e-8a11-0123456789ab")
            .await
            .unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (503, "unreachable"));
        let none = settings_with(&base, "");
        assert_eq!(
            get_donation_with(&none, "018f3b1e-7c3a-7b3e-8a11-0123456789ab")
                .await
                .unwrap_err()
                .code,
            "not_configured"
        );
    }

    #[tokio::test]
    async fn a_bad_donation_id_never_reaches_the_network() {
        let s = settings_with("http://127.0.0.1:9/api", &format!("k1:{SECRET}"));
        let e = get_donation_with(&s, "../subscriptions/x")
            .await
            .unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (400, "invalid_donation_id"));
    }

    #[tokio::test]
    async fn the_events_page_must_be_an_object_with_an_events_list() {
        let base = fake_aeiv().await;
        let s = settings_with(&base, &format!("k1:{SECRET}"));
        let page = get_events_with(&s, None, None, 100).await.expect("page");
        assert_eq!(page["events"].as_array().map(Vec::len), Some(1));
        let e = get_events_with(&s, Some("evt_empty"), None, 100)
            .await
            .unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (502, "bad_response"));
        let e = get_events_with(&s, Some("evt_bad"), None, 100)
            .await
            .unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (400, "invalid_cursor"));
    }

    #[test]
    fn a_donation_snapshot_answer_must_say_it_is_one() {
        let ok = json!({"object": "donation", "donation": {"status": "paid"}});
        assert_eq!(donation_snapshot(&ok).unwrap()["status"], "paid");
        for bad in [
            json!({"object": "subscription", "donation": {"status": "paid"}}),
            json!({"object": "donation", "donation": null}),
            json!({"object": "donation", "donation": "x"}),
            json!({"donation": {"status": "paid"}}),
        ] {
            assert_eq!(donation_snapshot(&bad).unwrap_err().status, 502);
        }
    }

    #[test]
    fn billing_svcs_answer_decides_the_inbox_status() {
        for (outcome, expected) in [
            ("applied", Some(PROCESSED)),
            ("unchanged", Some(PROCESSED)),
            ("stale", Some(STALE)),
            ("orphaned", Some(ORPHANED)),
            ("mismatch", Some(CONFLICT)),
            ("invalid", Some(CONFLICT)),
            ("something-new", None), // retried, not guessed
            ("", None),
        ] {
            assert_eq!(donation_outcome_status(outcome), expected, "{outcome}");
        }
    }

    fn tr(old: &str, new: &str) -> Transition {
        Transition {
            org_id: "o".into(),
            old: old.into(),
            new: new.into(),
        }
    }

    #[test]
    fn tick_counts_are_derived_from_the_transitions() {
        let r = TickResult {
            checked: 7,
            transitions: vec![
                tr("TRIAL_ACTIVE", "TRIAL_EXPIRED"),
                tr("TRIAL_EXPIRED", "SUSPENDED"),
                tr("ACTIVE", "CANCELLED"),
                tr("SUSPENDED", "DELETION_PENDING"),
                tr("SUSPENDED", "ACTIVE"),
                tr("TRIAL_EXPIRED", "TRIAL_ACTIVE"),
                tr("ACTIVE", "RENEWAL_DUE"), // not lapsed before: neither expiry nor reactivation
            ],
            held_back: vec!["x".into()],
            trial_notices: 2,
            complimentary_protected: 1,
            errors: 3,
        };
        let c = r.counts();
        assert_eq!(
            c.keys().cloned().collect::<Vec<_>>(),
            [
                "inspected",
                "updated",
                "expirations",
                "suspensions",
                "deletions_scheduled",
                "reactivations",
                "held_back",
                "trial_notices",
                "complimentary_protected",
                "errors"
            ]
        );
        let get = |k: &str| c[k].as_i64().unwrap();
        assert_eq!(
            (
                get("inspected"),
                get("updated"),
                get("expirations"),
                get("suspensions")
            ),
            (7, 7, 2, 1)
        );
        assert_eq!(
            (
                get("deletions_scheduled"),
                get("reactivations"),
                get("held_back"),
                get("trial_notices")
            ),
            (1, 2, 1, 2)
        );
        assert_eq!((get("complimentary_protected"), get("errors")), (1, 3));
    }

    #[test]
    fn the_held_back_state_is_recorded_one_second_before_suspension() {
        // Suspension due at 2026-12-01T09:00:00Z, now is later: record the last instant before it.
        let suspend_at = 1_796_115_600.0;
        assert_eq!(
            held_back_instant(suspend_at + 7_200.0, suspend_at),
            suspend_at - 1.0
        );
        // Not yet due: now wins.
        assert_eq!(
            held_back_instant(suspend_at - 100.0, suspend_at),
            suspend_at - 100.0
        );
    }

    #[test]
    fn aeiv_is_configured_only_with_a_valid_non_empty_key_set() {
        let ok = |secrets: &str| parse_secrets(secrets).is_ok_and(|k| !k.is_empty());
        assert!(ok(&format!("k1:{SECRET}")));
        assert!(!ok(""));
        assert!(!ok("k1:short"));
    }
}

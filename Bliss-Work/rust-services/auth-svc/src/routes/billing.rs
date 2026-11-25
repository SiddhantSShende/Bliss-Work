//! `routes/billing.py` and `routes/aeiv_webhook.py`.
//!
//! * `GET /auth/billing/status` (any member): `{status, access, isAdmin}`; admins also get plan, limits, seats, dates (`...Z`), `billedBy: "AEIV Global"`.
//! * `POST /auth/billing/handover` (org_admin, CSRF-guarded, body `{"purpose": "checkout"|"manage"}`): 503 `BILLING_NOT_CONFIGURED` without an API key; 409
//!   `COMPLIMENTARY_ACTIVE` while a complimentary grant is live (no token is minted);
//!   the caller is re-verified in the database; a `billing_handover_tokens` row is written and a 10-minute signed token returned as
//!   `{"url": <page or page/manage>?session=<token>, "origin", "expiresIn": 600}`. The token is never logged.
//! * `POST /auth/billing/refresh` (org_admin): one signed pull of AEIV's snapshot, `{applied, result}`; AEIV failure -> 502 `billing provider unavailable`.
//! * `POST /v1/integrations/aeiv/billing/webhook`: AEIV's server-to-server events, the ONLY way a payment changes entitlement. Raw body first (the signature
//!   covers the bytes); key by `X-AEIV-Key-Id`; HMAC over `"<t>." + raw body`, +/-300 s; 401 `{"error":"unauthorized"}` and store NOTHING on failure; 503 only when
//!   the secrets are misconfigured or the event could not be stored (so AEIV retries); duplicate/unknown org/version conflict/our own bug => stored, marked, 200
//!   `{"received": true}`; processing is bounded to 6 s (the worker retries beyond it). The public URL is `/api/v1/integrations/aeiv/billing/webhook` (Caddy rewrite).
//!
//! * `GET /auth/billing/donations/availability` (any member): `{"available": bool}`; `POST /auth/billing/donations/handover` (any LIVE member, CSRF-guarded,
//!   body `{"donationId": uuid}`): the signed hand-over to AEIV's hosted donation page. The browser names a donation id and nothing else: amount,
//!   currency, org and donor are read from billing-svc's record and the session. 503 `BILLING_NOT_CONFIGURED`, 404 (someone else's/unknown donation),
//!   409 `DONATION_NOT_PAYABLE`, 429 (10 tokens/user/minute), 502 (billing-svc unavailable).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::aeiv;
use crate::billing::{self, Policy, facts_from_row, resolve};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::members::require_live_admin;
use crate::security::{Authed, OrgAdmin, enforce_origin};
use crate::service;
use crate::state::AppState;
use crate::validate::Fields;

pub const TOKEN_TTL_SECONDS: i64 = 600;
/// `HTTPException` codes of the subscription hand-over.
pub const BILLING_NOT_CONFIGURED: &str = "BILLING_NOT_CONFIGURED";
pub const COMPLIMENTARY_ACTIVE: &str = "COMPLIMENTARY_ACTIVE";

/// `{"paymentStatus": "NOT_REQUIRED", "paymentAmountMinor": 0, "autoRenew": false}` for a complimentary subscription, else nothing.
pub fn complimentary_fields(complimentary: bool) -> Map<String, Value> {
    let mut m = Map::new();
    if complimentary {
        m.insert("paymentStatus".into(), json!("NOT_REQUIRED"));
        m.insert("paymentAmountMinor".into(), json!(0));
        m.insert("autoRenew".into(), json!(false));
    }
    m
}

/// `aeiv_webhook_rejected_total{reason}`: deliveries we did NOT accept. `signature`: AEIV (or anyone) sent something we could not verify -> a 401
/// AEIV parks as dead; `unavailable`: our fault (secrets missing/malformed, could not store) -> a 503 AEIV retries, then parks.
pub fn init_webhook_metrics() {
    metrics::describe_counter!(
        "aeiv_webhook_rejected_total",
        "AEIV webhook deliveries answered 401/503"
    );
    for reason in ["signature", "unavailable"] {
        // Exist from the start, so increase() sees the first rejection.
        metrics::counter!("aeiv_webhook_rejected_total", "reason" => reason).increment(0);
    }
}

fn rejected(reason: &'static str) {
    metrics::counter!("aeiv_webhook_rejected_total", "reason" => reason).increment(1);
}

fn z(v: Option<String>) -> Value {
    json!(v)
}

pub async fn billing_status(
    State(state): State<AppState>,
    Authed(p): Authed,
) -> ApiResult<Json<Value>> {
    let is_admin = p.is_org_admin();
    let policy = Policy::from_settings(&state.settings);
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    if sqlx::query_scalar::<_, i32>(
        "SELECT 1 FROM organization_subscriptions WHERE org_id = $1::uuid",
    )
    .bind(&p.org_id)
    .fetch_optional(tx.conn())
    .await?
    .is_none()
    {
        billing::create_trial(&mut tx, &p.org_id, &policy).await?;
    }
    let sql = format!(
        "SELECT aeiv_subscription_id, aeiv_status, cancel_at_period_end, subscription_status, complimentary_grant_id::text AS complimentary_grant_id, extract(epoch FROM trial_ends_at)::float8 AS trial_ends_at_e, \
                extract(epoch FROM current_period_end)::float8 AS current_period_end, extract(epoch FROM now())::float8 AS now, member_limit, over_limit, plan_type, \
                {} AS trial_ends, {} AS period_start, {} AS period_end, {} AS next_billing, \
                CASE WHEN subscription_status = 'DELETED' THEN NULL ELSE {} END AS suspend_at, CASE WHEN subscription_status = 'DELETED' THEN NULL ELSE {} END AS delete_at \
           FROM organization_subscriptions WHERE org_id = $1::uuid",
        dbx::iso_micro_z("trial_ends_at"),
        dbx::iso_micro_z("current_period_start"),
        dbx::iso_micro_z("current_period_end"),
        dbx::iso_micro_z("next_billing_date"),
        dbx::iso_micro_z(&format!(
            "({}) + make_interval(hours => $2::int)",
            billing::ANCHOR_SQL
        )),
        dbx::iso_micro_z(&format!(
            "({}) + make_interval(days => $3::int)",
            billing::ANCHOR_SQL
        ))
    );
    // The resolver reads `trial_ends_at` as epoch: alias it for `facts_from_row`.
    let sql = sql.replace("trial_ends_at_e", "trial_ends_at");
    let row = sqlx::query(&sql)
        .bind(&p.org_id)
        .bind(policy.recovery_hours as i32)
        .bind(policy.deletion_days as i32)
        .fetch_one(tx.conn())
        .await?;
    let (active, reserved) = billing::count_seats(&mut tx, &p.org_id, None).await?;
    tx.commit().await?;
    let now: f64 = row.try_get("now")?;
    let facts = facts_from_row(&row)?;
    let resolution = resolve(&facts, now, &policy);
    let limit = i64::from(row.try_get::<i32, _>("member_limit")?);
    let mut out = json!({"status": resolution.status.as_str(), "access": resolution.access, "isAdmin": is_admin});
    if !is_admin {
        return Ok(Json(out)); // members learn only whether the org is usable
    }
    // A complimentary subscription says so, and that nothing is owed (legacy: `base | complimentary | {...}`).
    let paid = facts
        .aeiv_subscription_id
        .as_deref()
        .is_some_and(|s| !s.is_empty());
    if let Value::Object(o) = &mut out {
        o.extend(complimentary_fields(facts.complimentary));
    }
    let extra = json!({
        "subscriptionType": billing::subscription_type(facts.complimentary, paid),
        "planType": row.try_get::<Option<String>, _>("plan_type")?, "memberLimit": limit, "activeMembers": active, "reservedInvitations": reserved,
        "availableSeats": (limit - active - reserved).max(0), "overLimit": active > limit,
        "trialEndsAt": z(row.try_get("trial_ends")?), "periodStart": z(row.try_get("period_start")?), "periodEnd": z(row.try_get("period_end")?),
        "nextBillingDate": z(row.try_get("next_billing")?), "cancelAtPeriodEnd": row.try_get::<Option<bool>, _>("cancel_at_period_end")?.unwrap_or(false),
        "suspendAt": z(row.try_get("suspend_at")?), "deleteAt": z(row.try_get("delete_at")?), "billedBy": "AEIV Global",
    });
    if let (Value::Object(o), Value::Object(e)) = (&mut out, extra) {
        o.extend(e);
    }
    Ok(Json(out))
}

pub async fn handover(
    State(state): State<AppState>,
    headers: HeaderMap,
    OrgAdmin(p): OrgAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let purpose = match f.raw("purpose").cloned() {
        None => {
            f.push(FieldIssue::body_missing("purpose"));
            None
        }
        Some(Value::String(s)) if s == "checkout" || s == "manage" => Some(s),
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "purpose"],
                "Input should be 'checkout' or 'manage'",
            ));
            None
        }
    };
    f.finish()?;
    let purpose = purpose.ok_or_else(ApiErr::internal)?;
    let keys = aeiv::parse_secrets(&state.settings.aeiv_api_secrets).unwrap_or_default();
    let Some((kid, secret)) = keys.first().cloned() else {
        // The server has no credentials for AEIV: nothing the admin can retry. A machine-readable code lets the UI say so instead of "try again".
        return Err(ApiErr::domain(
            503,
            BILLING_NOT_CONFIGURED,
            "billing is not configured on this server",
            None,
        ));
    };
    let jti = uuid::Uuid::new_v4().simple().to_string();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    require_live_admin(&mut tx, &p).await?;
    // A live complimentary grant has no AEIV subscription behind it, and AEIV events are not applied over it, so a checkout started now could take a
    // payment that never reaches this organization. Refuse before any token is minted.
    let ent = billing::get_entitlement(&mut tx, &p.org_id, &Policy::from_settings(&state.settings))
        .await?;
    if ent.complimentary && ent.status == billing::Status::Active {
        return Err(ApiErr::domain(
            409,
            COMPLIMENTARY_ACTIVE,
            "this organization has a complimentary subscription; there is nothing to buy or manage",
            None,
        ));
    }
    let user = service::user_dto(&state, &mut tx, &p.user_id, false).await?;
    let org_name: Option<String> = sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid")
        .bind(&p.org_id)
        .fetch_optional(tx.conn())
        .await?;
    let (Some(user), Some(org_name)) = (user, org_name.filter(|n| !n.is_empty())) else {
        return Err(ApiErr::not_found("not found"));
    };
    sqlx::query("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose) VALUES ($1, $2::uuid, $3::uuid, $4)").bind(&jti).bind(&p.org_id).bind(&p.user_id).bind(&purpose).execute(tx.conn()).await?;
    tx.commit().await?;
    let mut claims = Map::new();
    claims.insert("purpose".into(), json!(purpose));
    claims.insert("org_id".into(), json!(p.org_id));
    claims.insert(
        "org_name".into(),
        json!(org_name.chars().take(200).collect::<String>()),
    );
    claims.insert("admin_user_id".into(), json!(p.user_id));
    claims.insert("admin_email".into(), json!(user.email));
    claims.insert("jti".into(), json!(jti));
    claims.insert("iat".into(), json!(now));
    claims.insert("exp".into(), json!(now + TOKEN_TTL_SECONDS));
    if !state.settings.blisswork_app_url.is_empty() {
        claims.insert(
            "return_url".into(),
            json!(format!(
                "{}/app/settings/billing?billing=return",
                state.settings.blisswork_app_url.trim_end_matches('/')
            )),
        );
    }
    let token = aeiv::mint_handover_token(&claims, &kid, &secret);
    let page = state
        .settings
        .aeiv_billing_page_url
        .trim_end_matches('/')
        .to_owned();
    let url = if purpose == "manage" {
        format!("{page}/manage")
    } else {
        page
    };
    tracing::info!(org_id = %p.org_id, purpose = %purpose, "billing_handover_issued");
    Ok(Json(
        json!({"url": format!("{url}?session={token}"), "origin": state.settings.aeiv_billing_origin, "expiresIn": TOKEN_TTL_SECONDS}),
    ))
}

pub async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    OrgAdmin(p): OrgAdmin,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    {
        let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
        require_live_admin(&mut tx, &p).await?;
        tx.commit().await?;
    }
    match aeiv::pull_snapshot(&state, &p.org_id).await {
        Ok(out) => Ok(Json(
            json!({"applied": out.as_ref().is_some_and(|o| o.status == aeiv::PROCESSED), "result": out.map_or("no_subscription", |o| o.status)}),
        )),
        Err(e) => {
            tracing::warn!(org_id = %p.org_id, status = e.status, "billing_refresh_failed");
            Err(ApiErr::new(502, "billing provider unavailable"))
        }
    }
}

fn plain_json(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

pub async fn aeiv_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let header = |n: &str| {
        headers
            .get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned()
    };
    let kid = header("x-aeiv-key-id");
    let sig = headers
        .get("x-aeiv-signature")
        .and_then(|v| v.to_str().ok());
    let secrets = match aeiv::parse_secrets(&state.settings.aeiv_event_secrets) {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => {
            tracing::error!("aeiv_event_secrets_missing");
            rejected("unavailable");
            return plain_json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": "unavailable"}),
            );
        }
        Err(_) => {
            tracing::error!("aeiv_event_secrets_misconfigured");
            rejected("unavailable");
            return plain_json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": "unavailable"}),
            );
        }
    };
    let secret = secrets
        .iter()
        .find(|(k, _)| *k == kid)
        .map(|(_, s)| s.as_str());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    if !aeiv::verify_event_signature(sig, &body, secret, now, aeiv::TOLERANCE_SECONDS) {
        tracing::warn!(kid = %kid.chars().take(32).collect::<String>(), attempt = %header("x-aeiv-delivery-attempt"), "aeiv_webhook_signature_rejected");
        rejected("signature");
        return plain_json(StatusCode::UNAUTHORIZED, json!({"error": "unauthorized"}));
    }
    let header_id = header("x-aeiv-event-id");
    let envelope = serde_json::from_slice::<Value>(&body)
        .ok()
        .filter(Value::is_object);
    let envelope = match envelope {
        Some(e) if e.get("id").is_some_and(bliss_authz::truthy) => e,
        _ => {
            if header_id.is_empty() {
                tracing::error!("aeiv_webhook_unidentifiable_event");
                return plain_json(StatusCode::OK, json!({"received": true}));
            }
            json!({"id": header_id, "type": "unparseable", "data": {"_raw": String::from_utf8_lossy(&body).chars().take(20_000).collect::<String>()}})
        }
    };
    let stored: ApiResult<bool> = async {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let stored = aeiv::store_event(&mut tx, &envelope, "verified").await?;
        tx.commit().await?;
        Ok(stored)
    }
    .await;
    let stored = match stored {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e.message, "aeiv_webhook_store_failed");
            rejected("unavailable");
            return plain_json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": "unavailable"}),
            );
        }
    };
    if stored {
        let id = envelope
            .get("id")
            .map(bliss_authz::py_str)
            .unwrap_or_default();
        if tokio::time::timeout(
            std::time::Duration::from_secs(6),
            aeiv::process_event(&state, &id),
        )
        .await
        .is_err()
        {
            tracing::error!(event_id = %id, "aeiv_webhook_process_deferred");
        }
    }
    plain_json(StatusCode::OK, json!({"received": true}))
}

// ── donations (`routes/billing_donation.py`) ─────────────────────────────────

pub const DONATION_NOT_CONFIGURED: &str = "BILLING_NOT_CONFIGURED";
pub const NOT_PAYABLE: &str = "DONATION_NOT_PAYABLE";
/// Per user: a reload or a retry, never a loop.
pub const MAX_TOKENS_PER_MINUTE: i64 = 10;

/// `donations_available`: both halves are wired (BlissWork can sign for AEIV and can reach billing-svc) and donations are not switched off.
pub fn donations_available(settings: &crate::config::Settings) -> bool {
    settings.donations_enabled
        && aeiv::parse_secrets(&settings.aeiv_api_secrets).is_ok_and(|k| !k.is_empty())
        && crate::billing_svc::is_configured(settings)
}

/// Whether the AEIV-hosted donation flow is wired on this server, so the UI can say so instead of creating a donation it cannot pay. Separate from
/// `/auth/billing/status` on purpose. Reveals no configuration, only a yes/no.
pub async fn donation_availability(
    State(state): State<AppState>,
    Authed(_p): Authed,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({"available": donations_available(&state.settings)}),
    ))
}

/// `DonationHandoverRequest`: `{"donationId": <uuid string>}` (other keys are ignored); returns the canonical UUID text.
fn parse_donation_request(body: &[u8]) -> ApiResult<String> {
    let mut f = Fields::parse(body)?;
    let id = match f.raw("donationId").cloned() {
        None => {
            f.push(FieldIssue::body_missing("donationId"));
            None
        }
        Some(Value::String(s)) => {
            let canonical = crate::donation::canonical_uuid(&s);
            if canonical.is_none() {
                f.push(FieldIssue::new(
                    "value_error",
                    &["body", "donationId"],
                    "Value error, donationId must be a UUID",
                ));
            }
            canonical
        }
        Some(_) => {
            f.push(FieldIssue::new(
                "string_type",
                &["body", "donationId"],
                "Input should be a valid string",
            ));
            None
        }
    };
    f.finish()?;
    id.ok_or_else(ApiErr::internal)
}

fn not_payable() -> ApiErr {
    ApiErr::domain(409, NOT_PAYABLE, "this donation cannot be paid", None)
}

/// Whether billing-svc's record of a donation belongs to this caller (`orgId` and `userId` both match).
pub fn record_belongs_to(record: &Map<String, Value>, org_id: &str, user_id: &str) -> bool {
    record.get("orgId").and_then(Value::as_str) == Some(org_id)
        && record.get("userId").and_then(Value::as_str) == Some(user_id)
}

/// Only a `pending` AEIV-owned donation gets a token (a paid, refunded, disputed or legacy Razorpay one gets 409).
pub fn record_is_payable(record: &Map<String, Value>) -> bool {
    record.get("provider").and_then(Value::as_str) == Some("aeiv")
        && record.get("status").and_then(Value::as_str) == Some("pending")
}

/// `POST /auth/billing/donations/handover`: any LIVE member of the organisation may donate for it (the database is asked, not the JWT claim), and only
/// the user who created the donation can pay it. A fresh token (new jti) may be minted for the same donation at any time.
pub async fn donation_handover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let donation_id = parse_donation_request(&body)?;
    if !donations_available(&state.settings) {
        return Err(ApiErr::domain(
            503,
            DONATION_NOT_CONFIGURED,
            "donations are not configured on this server",
            None,
        ));
    }
    let keys = aeiv::parse_secrets(&state.settings.aeiv_api_secrets).unwrap_or_default();
    let Some((kid, secret)) = keys.first().cloned() else {
        return Err(ApiErr::internal());
    };
    {
        let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
        crate::members::require_live_member(&mut tx, &p).await?; // DB check, not just the JWT claim
        tx.commit().await?;
    }
    let record = match crate::billing_svc::get_donation(&state.settings, &donation_id).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(status = e.status, "donation_handover_billing_svc_failed");
            return Err(ApiErr::new(502, "donations are temporarily unavailable"));
        }
    };
    // Someone else's donation, or none at all: the same answer, so ids cannot be probed.
    let Some(record) = record.filter(|r| record_belongs_to(r, &p.org_id, &p.user_id)) else {
        return Err(ApiErr::not_found("donation not found"));
    };
    if !record_is_payable(&record) {
        return Err(not_payable());
    }
    let jti = uuid::Uuid::new_v4().simple().to_string();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing_handover_tokens WHERE admin_id = $1::uuid AND purpose = 'donation' AND created_at > now() - interval '1 minute'",
    )
    .bind(&p.user_id)
    .fetch_one(tx.conn())
    .await?;
    if recent >= MAX_TOKENS_PER_MINUTE {
        return Err(ApiErr::rate_limited("too many attempts; wait a moment", 60));
    }
    let user = service::user_dto(&state, &mut tx, &p.user_id, false).await?;
    let org_name: Option<String> = sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid")
        .bind(&p.org_id)
        .fetch_optional(tx.conn())
        .await?;
    let (Some(user), Some(org_name)) = (user, org_name.filter(|n| !n.is_empty())) else {
        return Err(ApiErr::not_found("not found"));
    };
    let claims = match crate::donation::build_claims(
        &donation_id,
        record.get("amountMinor").unwrap_or(&Value::Null),
        &p.org_id,
        &org_name,
        &p.user_id,
        &user.email,
        &jti,
        now,
        &state.settings.blisswork_app_url,
    ) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(donation_id = %donation_id, reason = %e, "donation_handover_invalid_claims");
            return Err(not_payable());
        }
    };
    sqlx::query(
        "INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose, donation_id) VALUES ($1, $2::uuid, $3::uuid, 'donation', CAST($4 AS uuid))",
    )
    .bind(&jti)
    .bind(&p.org_id)
    .bind(&p.user_id)
    .bind(&donation_id)
    .execute(tx.conn())
    .await?;
    tx.commit().await?;
    let token = aeiv::mint_handover_token(&claims, &kid, &secret);
    tracing::info!(org_id = %p.org_id, donation_id = %donation_id, "donation_handover_issued"); // never log the token
    let page = state.settings.aeiv_billing_page_url.trim_end_matches('/');
    Ok(Json(
        json!({"url": format!("{page}/donate?session={token}"), "origin": state.settings.aeiv_billing_origin, "expiresIn": crate::donation::TOKEN_TTL_SECONDS}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bliss_config::Env;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";
    const DID: &str = "018f3b1e-7c3a-7b3e-8a11-0123456789ab";

    fn settings(extra: &[(&str, &str)]) -> crate::config::Settings {
        let mut pairs = vec![("TB_ENV", "development")];
        pairs.extend_from_slice(extra);
        crate::config::Settings::from_env(&Env::from_pairs(pairs)).expect("settings")
    }

    fn wired() -> Vec<(&'static str, String)> {
        vec![
            ("AEIV_API_SECRETS", format!("k1:{SECRET}")),
            (
                "BILLING_INTERNAL_BASE",
                "http://billing-svc:8010".to_owned(),
            ),
            ("BILLING_INTERNAL_TOKEN", "bs-internal-token".to_owned()),
        ]
    }

    fn with(over: &[(&str, &str)]) -> crate::config::Settings {
        let base = wired();
        let mut pairs: Vec<(&str, &str)> = base.iter().map(|(k, v)| (*k, v.as_str())).collect();
        for (k, v) in over {
            pairs.retain(|(pk, _)| pk != k);
            pairs.push((k, v));
        }
        settings(&pairs)
    }

    #[test]
    fn donations_need_the_aeiv_key_billing_svc_and_the_switch() {
        assert!(donations_available(&with(&[])));
        assert!(!donations_available(&with(&[("AEIV_API_SECRETS", "")])));
        assert!(
            !donations_available(&with(&[("AEIV_API_SECRETS", "k1:short")])),
            "a malformed key set is not a key"
        );
        assert!(!donations_available(&with(&[(
            "BILLING_INTERNAL_BASE",
            ""
        )])));
        assert!(!donations_available(&with(&[(
            "BILLING_INTERNAL_TOKEN",
            ""
        )])));
        assert!(!donations_available(&with(&[(
            "DONATIONS_ENABLED",
            "false"
        )])));
        assert!(!donations_available(&settings(&[])));
    }

    #[test]
    fn the_body_is_one_donation_uuid_and_nothing_the_browser_adds_matters() {
        assert_eq!(
            parse_donation_request(
                format!(r#"{{"donationId": "{}"}}"#, DID.to_uppercase()).as_bytes()
            )
            .unwrap(),
            DID
        );
        // Extra keys (amount, currency, org) are ignored: nothing from the browser is ever signed.
        let ok = parse_donation_request(
            format!(r#"{{"donationId": "{DID}", "amountMinor": 100000000, "currency": "EUR", "orgId": "x"}}"#).as_bytes(),
        );
        assert_eq!(ok.unwrap(), DID);
        for bad in [
            r#"{"donationId": "1' OR '1'='1"}"#,
            r#"{"donationId": 5}"#,
            r#"{"donationId": null}"#,
            r"{}",
            r"[]",
            r"not json",
        ] {
            let e = parse_donation_request(bad.as_bytes()).unwrap_err();
            assert_eq!(e.status, 422, "{bad}");
        }
        let e = parse_donation_request(br#"{"donationId": "nope"}"#).unwrap_err();
        assert_eq!(
            e.body("")["error"]["details"]["fields"][0]["msg"],
            "Value error, donationId must be a UUID"
        );
    }

    #[test]
    fn only_the_creator_of_a_pending_aeiv_donation_can_pay_it() {
        let rec = |v: Value| v.as_object().cloned().expect("object");
        let r = rec(
            json!({"id": DID, "orgId": "o1", "userId": "u1", "provider": "aeiv", "status": "pending", "amountMinor": 2550}),
        );
        assert!(record_belongs_to(&r, "o1", "u1"));
        assert!(
            !record_belongs_to(&r, "o1", "u2"),
            "another user of the same org"
        );
        assert!(!record_belongs_to(&r, "o2", "u1"), "another org");
        assert!(!record_belongs_to(&rec(json!({"id": DID})), "o1", "u1"));
        assert!(record_is_payable(&r));
        for over in [
            json!({"status": "completed"}),
            json!({"status": "refunded"}),
            json!({"status": "disputed"}),
            json!({"provider": "razorpay"}),
        ] {
            let mut x = r.clone();
            x.extend(over.as_object().cloned().unwrap());
            assert!(!record_is_payable(&x), "{x:?}");
        }
    }

    #[test]
    fn complimentary_status_fields_are_added_only_for_a_grant() {
        assert!(complimentary_fields(false).is_empty());
        let m = complimentary_fields(true);
        assert_eq!(
            m.keys().cloned().collect::<Vec<_>>(),
            ["paymentStatus", "paymentAmountMinor", "autoRenew"]
        );
        assert_eq!(m["paymentStatus"], "NOT_REQUIRED");
        assert_eq!(m["paymentAmountMinor"], 0);
        assert_eq!(m["autoRenew"], false);
    }

    #[test]
    fn domain_errors_carry_the_machine_codes_the_ui_reads() {
        let e = ApiErr::domain(409, COMPLIMENTARY_ACTIVE, "m", None);
        assert_eq!(e.body("")["error"]["code"], "COMPLIMENTARY_ACTIVE");
        assert_eq!(
            not_payable().body("")["error"]["code"],
            "DONATION_NOT_PAYABLE"
        );
        assert_eq!(not_payable().status, 409);
        assert_eq!(MAX_TOKENS_PER_MINUTE, 10);
    }
}

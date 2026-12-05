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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}

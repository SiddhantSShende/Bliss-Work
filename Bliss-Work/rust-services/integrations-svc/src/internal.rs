//! Private service-to-service endpoint (`app/routes/internal.py`, `internal_claims.py`).
//!
//! `POST /internal/messages/send` - messaging-svc forwards a BlissWork message OUT to a connected
//! Slack/Teams/Gmail integration. NOT under `/api/v1` (no JWT); edge-blocked by the WAF; the
//! caller proves itself with the `X-Internal-Token` shared secret (constant-time compare).
//!
//! Idempotent on `messageId` (migration 0015): the same id is claimed at most once, and every
//! repeat - a Kafka redelivery, two workers racing, a caller retrying after losing the response -
//! replays the recorded outcome instead of sending a second real message. When a network fault
//! hits the provider call itself the outcome is unknown: the claim stays `sending` and the
//! caller gets 409 (never a 5xx a caller's breaker could read as "fall back and resend").

use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderMap;
use bliss_db::{OrgId, Tenant};
use bliss_error::ApiError;
use serde::Serialize;
use serde_json::{Map, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::app::{AppState, internal};
use crate::events::{ActivityCreated, emit_activity_created};
use crate::outbound::{self, SendFailure};
use crate::provider::HttpFailure;
use crate::validate::{Field, validate_object};

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SendResp {
    pub status: String,
    pub external_id: Option<String>,
    pub provider: Option<String>,
}

fn db_err(e: impl std::fmt::Display) -> ApiError {
    internal("database", e)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    Claimed,
    Sent,
    InProgress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    Failed,
}

impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Failed => "failed",
        }
    }
}

/// Atomically claim the right to call the provider for `message_id`.
///
/// Insert-first-then-resolve-the-conflict, never check-then-insert: two callers racing one id both
/// INSERT, the primary key lets exactly one commit, and the loser reads back whichever row won.
pub async fn claim_message_send(
    state: &AppState,
    org: Uuid,
    message_id: Uuid,
) -> Result<Claim, ApiError> {
    let mut tx = state
        .db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(db_err)?;
    let inserted = sqlx::query(
        "INSERT INTO message_send_attempts (message_id, org_id) VALUES ($1, $2) \
         ON CONFLICT (message_id) DO NOTHING",
    )
    .bind(message_id)
    .bind(org)
    .execute(tx.conn())
    .await
    .map_err(db_err)?;
    if inserted.rows_affected() == 1 {
        tx.commit().await.map_err(db_err)?;
        return Ok(Claim::Claimed);
    }
    let existing: Option<String> =
        sqlx::query_scalar("SELECT status FROM message_send_attempts WHERE message_id = $1")
            .bind(message_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(db_err)?;
    // Nothing deletes these rows, and RLS hides another org's: fail closed (retry later).
    let Some(status) = existing else {
        tx.commit().await.map_err(db_err)?;
        return Ok(Claim::InProgress);
    };
    if status == "sent" {
        tx.commit().await.map_err(db_err)?;
        return Ok(Claim::Sent);
    }
    if status != "failed" {
        tx.commit().await.map_err(db_err)?;
        return Ok(Claim::InProgress); // 'sending': another attempt owns this right now
    }
    // 'failed': a definitive prior attempt, safe to retry - but only for whichever caller wins
    // this transition, in case two retries of the same failed message race each other too.
    let reclaimed = sqlx::query(
        "UPDATE message_send_attempts SET status = 'sending', updated_at = now() \
         WHERE message_id = $1 AND status = 'failed'",
    )
    .bind(message_id)
    .execute(tx.conn())
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(if reclaimed.rows_affected() == 1 {
        Claim::Claimed
    } else {
        Claim::InProgress
    })
}

/// Record the terminal outcome of a claimed attempt. The provider call it follows is already
/// final, so retrying the UPDATE can never duplicate a send. Exhausting the retries re-raises:
/// the response IS a claim about what was persisted.
pub async fn resolve_message_send(
    state: &AppState,
    org: Uuid,
    message_id: Uuid,
    outcome: Outcome,
) -> Result<(), ApiError> {
    for attempt in 0..3u32 {
        let result: Result<(), String> = async {
            let mut tx = state
                .db
                .begin(Tenant::new(OrgId::new(org)))
                .await
                .map_err(|e| e.to_string())?;
            sqlx::query("UPDATE message_send_attempts SET status = $1, updated_at = now() WHERE message_id = $2")
                .bind(outcome.label())
                .bind(message_id)
                .execute(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())
        }
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(error) if attempt == 2 => {
                tracing::error!(message_id = %message_id, org = %org, outcome = outcome.label(), error = %error, "message_send_resolve_failed");
                return Err(ApiError::internal());
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(500) * 2u32.pow(attempt)).await,
        }
    }
    Ok(())
}

const UNKNOWN_OUTCOME: &str = "message send outcome unknown; needs manual review";

fn not_sent_status(failure: &HttpFailure) -> u16 {
    // A 4xx answer will repeat, so tell the caller to give up; anything else is worth retrying.
    match failure {
        HttpFailure::Status(code) if *code < 500 => 400,
        _ => 502,
    }
}

pub async fn internal_send(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<SendResp>, ApiError> {
    let bytes = axum::body::to_bytes(body, 1 << 20)
        .await
        .map_err(|_| ApiError::new(413, "request entity too large"))?;
    // FastAPI validates the body BEFORE the handler runs, so a 422 precedes the token check.
    let fields: Map<String, Value> = validate_object(
        &bytes,
        &[
            Field::required("orgId"),
            Field::required("connectionId"),
            Field::required("target"),
            Field::required("text"),
            Field::optional("subject"),
            Field::optional("messageId"),
        ],
    )?;
    let text_of = |key: &str| fields.get(key).and_then(Value::as_str).map(str::to_owned);
    let token = headers
        .get("x-internal-token")
        .and_then(|v| v.to_str().ok());
    if !bliss_internal_auth::matches(token, &state.internal_token) {
        return Err(ApiError::new(401, "unauthorized"));
    }
    let (org_raw, connection_raw, target, text) = (
        text_of("orgId").unwrap_or_default(),
        text_of("connectionId").unwrap_or_default(),
        text_of("target").unwrap_or_default(),
        text_of("text").unwrap_or_default(),
    );
    let subject = text_of("subject");
    let message_raw = text_of("messageId");
    // Legacy: a non-UUID id reaches Postgres as a bad parameter and surfaces as a 500.
    let parse = |value: &str| Uuid::parse_str(value).map_err(|_| ApiError::internal());
    let org = parse(&org_raw)?;
    let connection_id = parse(&connection_raw)?;
    let message_id = message_raw.as_deref().map(parse).transpose()?;

    // Trusted caller supplied the org: scope RLS to it.
    let mut tx = state
        .db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(db_err)?;
    let row = sqlx::query(
        "SELECT provider, access_token_enc, owner_user_id, created_by FROM integration_connections \
         WHERE id = $1 AND org_id = $2 AND status = 'connected'",
    )
    .bind(connection_id)
    .bind(org)
    .fetch_optional(tx.conn())
    .await
    .map_err(db_err)?;
    let Some(row) = row else {
        return Err(ApiError::new(404, "connection not found"));
    };
    let provider: String = row.try_get(0).map_err(db_err)?;
    let access_enc: Option<Vec<u8>> = row.try_get(1).map_err(db_err)?;
    let owner: Option<Uuid> = row.try_get(2).map_err(db_err)?;
    let created_by: Option<Uuid> = row.try_get(3).map_err(db_err)?;
    let token = state
        .cryptor
        .decrypt(&mut tx, &org.to_string(), access_enc.as_deref())
        .await
        .map_err(|e| internal("decrypt", e))?
        .filter(|t| !t.is_empty());
    tx.commit().await.map_err(db_err)?;
    let Some(token) = token else {
        return Err(ApiError::new(400, "connection has no token"));
    };

    if let Some(message_id) = message_id {
        match claim_message_send(&state, org, message_id).await? {
            Claim::Sent => {
                return Ok(Json(SendResp {
                    status: "sent".into(),
                    external_id: None,
                    provider: Some(provider),
                }));
            }
            // 409, not 503: never "integrations-svc is unhealthy, fall back" - a run of these must
            // not open a caller's breaker and resend a message that may already be on its way.
            Claim::InProgress => {
                return Err(ApiError::new(
                    409,
                    "this message is already being sent by another attempt",
                ));
            }
            Claim::Claimed => {}
        }
    }
    let fail = |code: u16, detail: String| ApiError::new(code, detail);
    let mark_failed = |state: AppState| async move {
        if let Some(message_id) = message_id {
            resolve_message_send(&state, org, message_id, Outcome::Failed).await
        } else {
            Ok(())
        }
    };

    let sent = outbound::send_via_connection(
        &state.http,
        &provider,
        &token,
        &target,
        &text,
        subject.as_deref(),
    )
    .await;
    let result = match sent {
        Ok(result) => result,
        Err(SendFailure::Unsupported(message)) => {
            // Nothing about this will work on a retry; the provider was never called.
            mark_failed(state.clone()).await?;
            return Err(fail(400, message));
        }
        Err(SendFailure::Outbound(error)) => {
            if error.ambiguous {
                if let Some(message_id) = message_id {
                    tracing::error!(message_id = %message_id, org = %org, error = %error.message, "message_send_outcome_unknown");
                }
                return Err(fail(409, UNKNOWN_OUTCOME.into()));
            }
            mark_failed(state.clone()).await?;
            if error.is_auth_error {
                // A 401 here is NOT a broken connection: re-arm token_expires_at so the refresh
                // worker renews it within a sweep, instead of waiting out the old expiry.
                let mut tx = state
                    .db
                    .begin(Tenant::new(OrgId::new(org)))
                    .await
                    .map_err(db_err)?;
                sqlx::query("UPDATE integration_connections SET token_expires_at = now() WHERE id = $1 AND org_id = $2")
                    .bind(connection_id)
                    .bind(org)
                    .execute(tx.conn())
                    .await
                    .map_err(db_err)?;
                tx.commit().await.map_err(db_err)?;
            }
            // 502 tells messaging-svc to try again; 400 would make it give up on a message a
            // token refresh would have delivered.
            return Err(fail(if error.retryable { 502 } else { 400 }, error.message));
        }
        Err(SendFailure::CircuitOpen(message)) => {
            // The breaker short-circuits BEFORE any request: provably not contacted.
            mark_failed(state.clone()).await?;
            return Err(fail(502, message));
        }
        Err(SendFailure::Http(failure @ (HttpFailure::Status(_) | HttpFailure::Connect(_)))) => {
            // The provider answered with an HTTP error status, or the request never left.
            mark_failed(state.clone()).await?;
            return Err(fail(
                not_sent_status(&failure),
                "the provider did not accept the message".into(),
            ));
        }
        Err(SendFailure::Http(HttpFailure::Transport(error))) | Err(SendFailure::Decode(error)) => {
            // AMBIGUOUS: a fault on the provider call itself. The provider may already have
            // accepted the send, so the claim stays 'sending' rather than letting a redelivery
            // resend a message that may be sitting on the far side.
            if let Some(message_id) = message_id {
                tracing::error!(message_id = %message_id, org = %org, error = %error, "message_send_outcome_unknown");
            }
            return Err(fail(409, UNKNOWN_OUTCOME.into()));
        }
    };

    if let Some(message_id) = message_id {
        resolve_message_send(&state, org, message_id, Outcome::Sent).await?;
    }
    // Mirror the send into provider_activity and emit the live-hub event, atomically.
    let org_text = org.to_string();
    let mut tx = state
        .db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(db_err)?;
    let activity_id = Uuid::now_v7();
    let body_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&text))
        .await
        .map_err(|e| internal("encrypt", e))?;
    let peer_enc = state
        .cryptor
        .encrypt(&mut tx, &org_text, Some(&target))
        .await
        .map_err(|e| internal("encrypt", e))?;
    sqlx::query(
        "INSERT INTO provider_activity \
            (id, org_id, owner_user_id, connection_id, provider, direction, kind, peer_enc, body_enc, status, occurred_at) \
         VALUES ($1, $2, $3, $4, $5, 'outbound', $6, $7, $8, 'sent', now())",
    )
    .bind(activity_id)
    .bind(org)
    .bind(owner)
    .bind(connection_id)
    .bind(&provider)
    .bind(result.kind)
    .bind(peer_enc)
    .bind(body_enc)
    .execute(tx.conn())
    .await
    .map_err(db_err)?;
    let recipient = created_by.or(owner).map(|id| id.to_string());
    emit_activity_created(
        &mut tx,
        ActivityCreated {
            org_id: org,
            recipient_id: recipient.as_deref(),
            activity_id,
            connection_id,
            provider: &provider,
            kind: result.kind,
            direction: "outbound",
        },
    )
    .await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(SendResp {
        status: "sent".into(),
        external_id: result.external_id,
        provider: Some(provider),
    }))
}

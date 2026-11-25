//! Pull the SERVER's record of who was in which call from messaging-svc into `meeting_stints`. Port of
//! `services/telemetry-svc/app/meeting_sync.py`.
//!
//! Meeting time used to be something a client CLAIMED. messaging-svc knows authoritatively when every
//! participant was in a call (it admits them to the room) and keeps a ledger of continuous stints (a rejoin
//! is a second stint, not a lost gap). This copies that ledger so the reconciler can use it: a stint is the
//! highest-ranked MEETING observation, and clients can no longer claim MEETING at all.
//!
//! A PULL in the roller: the Kafka consumer never calls another service, and this is one batched read per
//! roll. A cursor plus an idempotent upsert means a missed run, a restart or a replayed page loses and
//! duplicates nothing. The failure mode is honest: if messaging-svc is unreachable, meeting time stops
//! growing and `meeting_sync_state` says so; it NEVER falls back to a client's claim.
//!
//! The cursor is `(updated_at, id)`. messaging-svc stamps `updated_at` with its TRANSACTION's `now()`, so a
//! long transaction can commit a stint timestamped before one the cursor already passed; every pull
//! therefore starts `MEETING_SYNC_OVERLAP_S` behind the cursor. Safe, because the upsert only ever moves a
//! stint forward in `source_updated_at`. The cursor never moves backwards.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use chrono::{DateTime, FixedOffset};
use serde_json::Value;

use crate::activity::python_isoformat;

const TIMEOUT: Duration = Duration::from_secs(5);
const ZERO_UUID: &str = "00000000-0000-0000-0000-000000000000";
const UPSERT_CHUNK: usize = 500;

#[derive(Debug, Clone)]
pub struct MeetingSyncConfig {
    pub enabled: bool,
    pub base: String,
    pub token: String,
    pub overlap_seconds: i64,
    pub page_size: i64,
    pub max_pages: i64,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MeetingSyncError(pub String);

pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .map_err(|error| format!("meeting sync HTTP client configuration failed: {error}"))
}

struct State {
    after_updated_at: DateTime<FixedOffset>,
    after_id: String,
}

/// The stints and the cursor to resume from, after reading every page to the end of the feed (bounded). No
/// database transaction is open while this runs.
async fn fetch(
    http: &reqwest::Client,
    config: &MeetingSyncConfig,
    after: DateTime<FixedOffset>,
    after_id: &str,
) -> Result<(Vec<Value>, DateTime<FixedOffset>, String), MeetingSyncError> {
    if config.token.is_empty() {
        return Err(MeetingSyncError(
            "MESSAGING_INTERNAL_TOKEN is not configured".into(),
        ));
    }
    let url = format!(
        "{}/internal/calls/stints",
        config.base.trim_end_matches('/')
    );
    let mut stints: Vec<Value> = Vec::new();
    let (mut cursor, mut cursor_id) = (after, after_id.to_owned());
    for _ in 0..config.max_pages {
        let response = crate::trace::apply(
            http.get(&url)
                .header("X-Internal-Token", &config.token)
                .query(&[
                    ("afterUpdatedAt", python_isoformat(&cursor)),
                    ("afterId", cursor_id.clone()),
                    ("limit", config.page_size.to_string()),
                ]),
        )
        .send()
        .await
        .map_err(|error| {
            MeetingSyncError(format!("messaging-svc unreachable: {}", short(&error)))
        })?;
        if response.status().as_u16() != 200 {
            return Err(MeetingSyncError(format!(
                "messaging-svc answered {}",
                response.status().as_u16()
            )));
        }
        let malformed = || MeetingSyncError("messaging-svc returned a malformed page".into());
        let body: Value = response.json().await.map_err(|_| malformed())?;
        let page = body
            .get("stints")
            .and_then(Value::as_array)
            .ok_or_else(malformed)?;
        let next = body
            .get("nextUpdatedAt")
            .and_then(Value::as_str)
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .ok_or_else(malformed)?;
        let next_id = match body.get("nextId") {
            Some(Value::String(text)) => text.clone(),
            Some(other) if !other.is_null() => other.to_string(),
            _ => return Err(malformed()),
        };
        let more = body.get("hasMore").is_some_and(|value| match value {
            Value::Bool(flag) => *flag,
            Value::Null => false,
            Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
            Value::String(text) => !text.is_empty(),
            Value::Array(items) => !items.is_empty(),
            Value::Object(map) => !map.is_empty(),
        });
        stints.extend(page.iter().cloned());
        (cursor, cursor_id) = (next, next_id);
        if !more {
            break;
        }
    }
    Ok((stints, cursor, cursor_id))
}

/// The error class only, never the URL or any text that could carry a secret.
fn short(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else {
        "request"
    }
}

/// One pull. `Some(written)` on success, `None` when disabled or failed (the failure is recorded in
/// `meeting_sync_state` and logged; it NEVER raises into the roller).
pub async fn sync_meeting_stints(
    db: &Db,
    http: &reqwest::Client,
    config: &MeetingSyncConfig,
) -> Option<usize> {
    if !config.enabled {
        return None;
    }
    match run(db, http, config).await {
        Ok(written) => Some(written),
        Err(error) => {
            tracing::warn!(error = %error, "meeting_sync_failed");
            record_failure(db, &error.0).await;
            None
        }
    }
}

async fn run(
    db: &Db,
    http: &reqwest::Client,
    config: &MeetingSyncConfig,
) -> Result<usize, MeetingSyncError> {
    let failed = |error: &dyn std::fmt::Display| MeetingSyncError(format!("database: {error}"));
    let state = {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| failed(&e))?;
        let row = sqlx::query_as::<_, (String, String)>(
            "SELECT to_char(after_updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"+00:00\"'), \
                    after_id::text FROM meeting_sync_state WHERE id = 1",
        )
        .fetch_one(tx.conn())
        .await
        .map_err(|e| failed(&e))?;
        tx.commit().await.map_err(|e| failed(&e))?;
        State {
            after_updated_at: DateTime::parse_from_rfc3339(&row.0).map_err(|e| failed(&e))?,
            after_id: row.1,
        }
    };
    let start = state.after_updated_at - chrono::Duration::seconds(config.overlap_seconds);
    let (stints, cursor, cursor_id) = fetch(http, config, start, ZERO_UUID).await?;

    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|e| failed(&e))?;
    let mut written = 0;
    for chunk in stints.chunks(UPSERT_CHUNK) {
        sqlx::query(
            "INSERT INTO meeting_stints \
                 (stint_id, org_id, user_id, call_id, joined_at, left_at, source_updated_at, origin, synced_at) \
             SELECT (x->>'id')::uuid, (x->>'orgId')::uuid, (x->>'userId')::uuid, (x->>'callId')::uuid, \
                    (x->>'joinedAt')::timestamptz, (x->>'leftAt')::timestamptz, \
                    (x->>'updatedAt')::timestamptz, COALESCE(x->>'origin', 'trigger'), now() \
               FROM jsonb_array_elements(CAST($1 AS jsonb)) x \
             ON CONFLICT (stint_id) DO UPDATE SET \
                 joined_at = EXCLUDED.joined_at, left_at = EXCLUDED.left_at, \
                 source_updated_at = EXCLUDED.source_updated_at, origin = EXCLUDED.origin, synced_at = now() \
              WHERE EXCLUDED.source_updated_at >= meeting_stints.source_updated_at",
        )
        .bind(serde_json::to_string(chunk).map_err(|e| failed(&e))?)
        .execute(tx.conn())
        .await
        .map_err(|e| failed(&e))?;
        written += chunk.len();
    }
    // Never move the cursor backwards: an empty overlap read returns the cursor we sent.
    let (new_after, new_id) = if cursor >= state.after_updated_at {
        (cursor, cursor_id)
    } else {
        (state.after_updated_at, state.after_id)
    };
    sqlx::query(
        "UPDATE meeting_sync_state \
            SET after_updated_at = CAST($1 AS timestamptz), after_id = CAST($2 AS uuid), last_ok_at = now(), \
                last_error = NULL, last_error_at = NULL, stints_total = stints_total + $3 \
          WHERE id = 1",
    )
    .bind(new_after.to_rfc3339_opts(chrono::SecondsFormat::Micros, false))
    .bind(new_id)
    .bind(i64::try_from(written).unwrap_or(i64::MAX))
    .execute(tx.conn())
    .await
    .map_err(|e| failed(&e))?;
    tx.commit().await.map_err(|e| failed(&e))?;
    Ok(written)
}

async fn record_failure(db: &Db, message: &str) {
    let Ok(mut tx) = db.begin_system(SystemPurpose::CrossOrgWorker).await else {
        return;
    };
    let cut: String = message.chars().take(300).collect();
    if sqlx::query(
        "UPDATE meeting_sync_state SET last_error = $1, last_error_at = now() WHERE id = 1",
    )
    .bind(cut)
    .execute(tx.conn())
    .await
    .is_ok()
    {
        let _ = tx.commit().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Query, State as AxumState};
    use axum::http::HeaderMap;
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    type Seen = Arc<Mutex<Vec<(Option<String>, HashMap<String, String>)>>>;

    async fn serve(pages: Vec<Value>, status: u16) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let queue = Arc::new(Mutex::new(pages));
        #[allow(clippy::type_complexity, reason = "one-off nested test state tuple")]
        async fn handler(
            AxumState((queue, seen, status)): AxumState<(Arc<Mutex<Vec<Value>>>, Seen, u16)>,
            headers: HeaderMap,
            Query(query): Query<HashMap<String, String>>,
        ) -> (axum::http::StatusCode, Json<Value>) {
            let token = headers
                .get("x-internal-token")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            seen.lock().unwrap().push((token, query));
            let mut pages = queue.lock().unwrap();
            let body = if pages.is_empty() {
                json!({})
            } else {
                pages.remove(0)
            };
            (
                axum::http::StatusCode::from_u16(status).unwrap(),
                Json(body),
            )
        }
        let app = Router::new()
            .route("/internal/calls/stints", get(handler))
            .with_state((queue, Arc::clone(&seen), status));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}/"), seen)
    }

    fn config(base: &str, token: &str) -> MeetingSyncConfig {
        MeetingSyncConfig {
            enabled: true,
            base: base.into(),
            token: token.into(),
            overlap_seconds: 300,
            page_size: 2,
            max_pages: 3,
        }
    }

    fn page(ids: &[&str], next: &str, more: bool) -> Value {
        json!({"stints": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>(),
               "nextUpdatedAt": next, "nextId": "00000000-0000-0000-0000-0000000000ff", "hasMore": more})
    }

    #[tokio::test]
    async fn pages_are_followed_from_the_cursor_with_the_internal_token_until_the_feed_ends() {
        let (base, seen) = serve(
            vec![
                page(&["a", "b"], "2026-11-20T10:00:00Z", true),
                page(&["c"], "2026-11-20T10:05:00Z", false),
            ],
            200,
        )
        .await;
        let http = client().unwrap();
        let after = DateTime::parse_from_rfc3339("2026-11-20T09:00:00+00:00").unwrap();
        let (stints, cursor, cursor_id) = fetch(&http, &config(&base, "tok"), after, ZERO_UUID)
            .await
            .unwrap();
        assert_eq!(stints.len(), 3);
        assert_eq!(python_isoformat(&cursor), "2026-11-20T10:05:00+00:00");
        assert_eq!(cursor_id, "00000000-0000-0000-0000-0000000000ff");
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0.as_deref(), Some("tok"));
        assert_eq!(calls[0].1["afterUpdatedAt"], "2026-11-20T09:00:00+00:00");
        assert_eq!(calls[0].1["afterId"], ZERO_UUID);
        assert_eq!(calls[0].1["limit"], "2");
        assert_eq!(
            calls[1].1["afterUpdatedAt"], "2026-11-20T10:00:00+00:00",
            "the second page starts at the first page's cursor"
        );
    }

    #[tokio::test]
    async fn the_read_is_bounded_and_failures_are_honest() {
        let endless: Vec<Value> = (0..10)
            .map(|_| page(&["x"], "2026-11-20T10:00:00Z", true))
            .collect();
        let (base, seen) = serve(endless, 200).await;
        let http = client().unwrap();
        let after = DateTime::parse_from_rfc3339("2026-11-20T09:00:00+00:00").unwrap();
        fetch(&http, &config(&base, "tok"), after, ZERO_UUID)
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().len(),
            3,
            "at most MEETING_SYNC_MAX_PAGES pages per pull"
        );

        let (base, _) = serve(vec![], 503).await;
        let error = fetch(&http, &config(&base, "tok"), after, ZERO_UUID)
            .await
            .unwrap_err();
        assert_eq!(error.0, "messaging-svc answered 503");
        let (base, _) = serve(vec![json!({"stints": "nope"})], 200).await;
        assert_eq!(
            fetch(&http, &config(&base, "tok"), after, ZERO_UUID)
                .await
                .unwrap_err()
                .0,
            "messaging-svc returned a malformed page"
        );
        let error = fetch(
            &http,
            &config("http://127.0.0.1:1", "tok"),
            after,
            ZERO_UUID,
        )
        .await
        .unwrap_err();
        assert!(
            error.0.starts_with("messaging-svc unreachable: "),
            "{}",
            error.0
        );
        let error = fetch(&http, &config(&base, ""), after, ZERO_UUID)
            .await
            .unwrap_err();
        assert_eq!(
            error.0, "MESSAGING_INTERNAL_TOKEN is not configured",
            "no secret: never a fallback to client claims"
        );
    }
}

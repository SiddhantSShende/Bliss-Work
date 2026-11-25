//! Cross-site routing workers (`routing/consumer.py`, `reporter.py`, `notify.py`).
//!
//! * [`consume`]: ONE Kafka consumer on `routing.events.v1`, group `auth-routing-<SITE_ID>`, earliest, manual commit after EACH message. Events are applied
//!   so a repeat or out-of-order delivery is harmless: `occurredAt` is a VERSION (`... WHERE routing_directory.updated_at <= EXCLUDED.updated_at`; revokes are
//!   written as inserts too, so a revoke that overtakes its upsert wins). A malformed event is skipped (`auth_routing_events_skipped_total{reason="malformed"}`),
//!   a permanent DB rejection (SQLSTATE 22/23) is skipped (`rejected_by_db`), a transient failure retries with 1 s doubling to 30 s
//!   (`auth_routing_apply_retries_total`) and never commits past the event. Started only when `SITE_ENDPOINTS` names at least one peer (legacy
//!   `_routing_consumer_started`). Stuck-consumer gauges via `bliss_kafka::stuck::StuckTracker` (one per task, outside the reconnect loop).
//! * [`report`]: every `SITE_CAPACITY_REPORT_SECONDS` write this site's own `site_capacity` row (`pg_database_size` vs `SITE_STORAGE_CEILING_GB`) and queue
//!   `site.capacity.reported` through the OUTBOX (keyed by site). Runs ALWAYS (placement reads this site's own row even single-site); first backfills
//!   directory rows for orgs that predate the directory (`routing::backfill_local_orgs`).
//! * [`notify_capacity_alerts`] / [`notify_ops_no_capacity`]: fire-and-forget (log at ERROR + optional webhook POST `{kind, site, text}` to
//!   `OPS_ALERT_WEBHOOK_URL`, 5 s), 900 s cooldown per site, never awaited by a request.
//!
//! Difference: the consumer's event timestamp is validated by PostgreSQL (`::timestamptz`), so an unparseable `occurredAt` is skipped as `rejected_by_db`
//! rather than `malformed`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bliss_db::Db;
use bliss_kafka::consumer::Consumer;
use bliss_kafka::retry::{FailureClass, classify_postgres_error};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use serde_json::Value;
use tokio::sync::watch;

use crate::config::Settings;
use crate::dbx;
use crate::events::enqueue_event;
use crate::routing::{self, SiteCapacity, TOPIC_ROUTING};

const RETRY_SECONDS: u64 = 5;
const APPLY_RETRY_BASE: u64 = 1;
const APPLY_RETRY_MAX: u64 = 30;
const ALERT_COOLDOWN: Duration = Duration::from_secs(900);
const GB: i64 = 1 << 30;

/// A decoded routing event (`routing/events.parse`).
#[derive(Clone, Debug, PartialEq)]
pub enum Decoded {
    Upsert {
        key_type: String,
        key_value: String,
        home_site: String,
        expires_at: Option<String>,
        occurred_at: String,
    },
    Revoke {
        key_type: String,
        key_value: String,
        occurred_at: String,
    },
    Capacity {
        site: String,
        used_bytes: i64,
        ceiling_bytes: i64,
        occurred_at: String,
    },
}

/// `parse`: `None` for an event type this site does not act on or one that is unusable.
pub fn parse(event: &Value) -> Option<Decoded> {
    let object = event.as_object()?;
    let occurred = object
        .get("occurredAt")?
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_owned();
    match object.get("type")?.as_str()? {
        "site.capacity.reported" => {
            let site = object
                .get("site")?
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned();
            let used = object.get("usedBytes")?.as_i64()?;
            let ceiling = object.get("ceilingBytes")?.as_i64()?;
            Some(Decoded::Capacity {
                site,
                used_bytes: used,
                ceiling_bytes: ceiling,
                occurred_at: occurred,
            })
        }
        kind @ ("routing.upserted" | "routing.revoked") => {
            let key_type = object.get("keyType")?.as_str()?;
            if key_type != routing::KEY_ORG && key_type != routing::KEY_INVITE {
                return None;
            }
            let key_value = object
                .get("keyValue")?
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned();
            if kind == "routing.revoked" {
                return Some(Decoded::Revoke {
                    key_type: key_type.to_owned(),
                    key_value,
                    occurred_at: occurred,
                });
            }
            let home = object
                .get("homeSite")?
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned();
            let expires = object
                .get("expiresAt")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            Some(Decoded::Upsert {
                key_type: key_type.to_owned(),
                key_value,
                home_site: home,
                expires_at: expires,
                occurred_at: occurred,
            })
        }
        _ => None,
    }
}

/// `directory.apply_event` / `apply_capacity` in one bypass transaction.
async fn apply(db: &Db, decoded: &Decoded) -> Result<(), sqlx::Error> {
    let mut tx = dbx::begin_bypass(db)
        .await
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    match decoded {
        Decoded::Capacity {
            site,
            used_bytes,
            ceiling_bytes,
            occurred_at,
        } => {
            sqlx::query(
                "INSERT INTO site_capacity (site, used_bytes, ceiling_bytes, reported_at) VALUES ($1, $2, $3, $4::timestamptz) \
                 ON CONFLICT (site) DO UPDATE SET used_bytes = EXCLUDED.used_bytes, ceiling_bytes = EXCLUDED.ceiling_bytes, reported_at = EXCLUDED.reported_at, updated_at = now() \
                 WHERE site_capacity.reported_at <= EXCLUDED.reported_at",
            )
            .bind(site)
            .bind(used_bytes)
            .bind(ceiling_bytes)
            .bind(occurred_at)
            .execute(tx.conn())
            .await?;
        }
        Decoded::Revoke {
            key_type,
            key_value,
            occurred_at,
        } => {
            // Written as an insert too, in case the revoke overtakes the upsert it belongs to.
            sqlx::query(
                "INSERT INTO routing_directory (key_type, key_value, home_site, revoked_at, updated_at) VALUES ($1, $2, '', $3::timestamptz, $3::timestamptz) \
                 ON CONFLICT (key_type, key_value) DO UPDATE SET revoked_at = EXCLUDED.revoked_at, updated_at = EXCLUDED.updated_at \
                 WHERE routing_directory.updated_at <= EXCLUDED.updated_at",
            )
            .bind(key_type)
            .bind(key_value)
            .bind(occurred_at)
            .execute(tx.conn())
            .await?;
        }
        Decoded::Upsert {
            key_type,
            key_value,
            home_site,
            expires_at,
            occurred_at,
        } => {
            sqlx::query(
                "INSERT INTO routing_directory (key_type, key_value, home_site, expires_at, updated_at) VALUES ($1, $2, $3, $4::timestamptz, $5::timestamptz) \
                 ON CONFLICT (key_type, key_value) DO UPDATE SET home_site = EXCLUDED.home_site, expires_at = EXCLUDED.expires_at, updated_at = EXCLUDED.updated_at \
                 WHERE routing_directory.updated_at <= EXCLUDED.updated_at",
            )
            .bind(key_type)
            .bind(key_value)
            .bind(home_site)
            .bind(expires_at)
            .bind(occurred_at)
            .execute(tx.conn())
            .await?;
        }
    }
    tx.commit()
        .await
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))
}

fn is_permanent(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(db) => {
            classify_postgres_error(db.code().as_deref()) == FailureClass::Permanent
        }
        _ => false,
    }
}

/// Returns false when stop was requested while retrying.
async fn process(db: &Db, payload: &[u8], offset: i64, stop: &mut watch::Receiver<bool>) -> bool {
    let decoded = match serde_json::from_slice::<Value>(payload) {
        Ok(v @ Value::Object(_)) => parse(&v),
        _ => {
            metrics::counter!("auth_routing_events_skipped_total", "reason" => "malformed")
                .increment(1);
            tracing::error!(reason = "malformed", offset, "routing_event_skipped");
            return true;
        }
    };
    let Some(decoded) = decoded else { return true };
    let mut attempt = 0u32;
    loop {
        match apply(db, &decoded).await {
            Ok(()) => return true,
            Err(error) if is_permanent(&error) => {
                metrics::counter!("auth_routing_events_skipped_total", "reason" => "rejected_by_db").increment(1);
                tracing::error!(reason = "rejected_by_db", err = %error, offset, "routing_event_skipped");
                return true;
            }
            Err(error) => {
                attempt += 1;
                let delay = (APPLY_RETRY_BASE << (attempt - 1).min(10)).min(APPLY_RETRY_MAX);
                metrics::counter!("auth_routing_apply_retries_total").increment(1);
                tracing::warn!(err = %error, offset, attempt, retry_in = delay, "routing_event_apply_retry");
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(delay)) => {}
                    _ = stop.changed() => { if *stop.borrow() { return false; } }
                }
            }
        }
    }
}

/// The consumer loop; reconnects after any error. `group` is `auth-routing-<SITE_ID>` (leaked once: the stuck tracker wants `&'static str`).
pub async fn consume(
    db: Db,
    brokers: Vec<String>,
    security: SecurityConfig,
    site_id: String,
    mut stop: watch::Receiver<bool>,
) {
    let group: &'static str = Box::leak(format!("auth-routing-{site_id}").into_boxed_str());
    let mut tracker = StuckTracker::new("auth-svc", group);
    tracing::info!(topic = TOPIC_ROUTING, "routing_consumer_started");
    while !*stop.borrow() {
        let consumer = match Consumer::new(&brokers, group, &[TOPIC_ROUTING], security.clone()) {
            Ok(c) => c,
            Err(error) => {
                tracing::warn!(err = %error, "routing_consumer_error");
                tokio::select! { () = tokio::time::sleep(Duration::from_secs(RETRY_SECONDS)) => {}, _ = stop.changed() => {} }
                continue;
            }
        };
        loop {
            let message = tokio::select! {
                m = consumer.recv() => m,
                _ = stop.changed() => { if *stop.borrow() { break; } continue; }
            };
            let message = match message {
                Ok(m) => m,
                Err(error) => {
                    tracing::warn!(err = %error, "routing_consumer_error");
                    tokio::time::sleep(Duration::from_secs(RETRY_SECONDS)).await;
                    break;
                }
            };
            tracker.on_batch_fetched(std::slice::from_ref(&message));
            let payload = message.payload.clone().unwrap_or_default();
            if !process(&db, &payload, message.offset, &mut stop).await {
                break;
            }
            if let Err(error) =
                consumer.commit_offset(&message.topic, message.partition, message.offset)
            {
                tracing::warn!(err = %error, "routing_consumer_error");
                break;
            }
            tracker.on_commit([TOPIC_ROUTING]);
        }
    }
    tracker.on_shutdown();
    tracing::info!("routing_consumer_stopped");
}

// ── reporter ─────────────────────────────────────────────────────────────────

async fn backfill_once(db: &Db, site: &str) -> Result<usize, String> {
    let mut tx = dbx::begin_bypass(db).await.map_err(|e| e.to_string())?;
    let n = routing::backfill_local_orgs(&mut tx, site, 500)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    if n > 0 {
        tracing::info!(orgs = n, site = site, "routing_backfill");
    }
    Ok(n)
}

/// One capacity report: local `site_capacity` row + the replicated event through the outbox.
pub async fn report_once(db: &Db, settings: &Settings) -> Result<(), String> {
    let ceiling = settings.site_storage_ceiling_gb.saturating_mul(GB);
    let mut tx = dbx::begin_bypass(db).await.map_err(|e| e.to_string())?;
    let used: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
    let event = routing::site_capacity_reported(&settings.site_id, used, ceiling);
    let occurred = event["occurredAt"].as_str().unwrap_or_default().to_owned();
    apply_capacity_tx(&mut tx, &settings.site_id, used, ceiling, &occurred)
        .await
        .map_err(|e| e.to_string())?;
    enqueue_event(&mut tx, TOPIC_ROUTING, &settings.site_id, &event)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    let pct = if ceiling > 0 {
        used as f64 / ceiling as f64 * 100.0
    } else {
        100.0
    };
    tracing::info!(site = %settings.site_id, used_gb = (used as f64 / GB as f64 * 10.0).round() / 10.0, pct = (pct * 10.0).round() / 10.0, "capacity_reported");
    Ok(())
}

async fn apply_capacity_tx(
    tx: &mut bliss_db::Tx,
    site: &str,
    used: i64,
    ceiling: i64,
    occurred_at: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO site_capacity (site, used_bytes, ceiling_bytes, reported_at) VALUES ($1, $2, $3, $4::timestamptz) \
         ON CONFLICT (site) DO UPDATE SET used_bytes = EXCLUDED.used_bytes, ceiling_bytes = EXCLUDED.ceiling_bytes, reported_at = EXCLUDED.reported_at, updated_at = now() \
         WHERE site_capacity.reported_at <= EXCLUDED.reported_at",
    )
    .bind(site)
    .bind(used)
    .bind(ceiling)
    .bind(occurred_at)
    .execute(tx.conn())
    .await?;
    Ok(())
}

pub async fn report(db: Db, settings: std::sync::Arc<Settings>, mut stop: watch::Receiver<bool>) {
    tracing::info!(site = %settings.site_id, "capacity_reporter_started");
    if let Err(error) = backfill_once(&db, &settings.site_id).await {
        tracing::warn!(err = %error, "routing_backfill_failed");
    }
    while !*stop.borrow() {
        if let Err(error) = report_once(&db, &settings).await {
            tracing::warn!(err = %error, "capacity_report_failed");
        }
        let wait = Duration::from_secs(
            u64::try_from(settings.site_capacity_report_seconds)
                .unwrap_or(60)
                .max(1),
        );
        tokio::select! { () = tokio::time::sleep(wait) => {}, _ = stop.changed() => {} }
    }
}

// ── notify ───────────────────────────────────────────────────────────────────

static LAST_SENT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn should_send(key: &str) -> bool {
    let Ok(mut guard) = LAST_SENT.lock() else {
        return true;
    };
    let map = guard.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    if map
        .get(key)
        .is_some_and(|last| now.duration_since(*last) < ALERT_COOLDOWN)
    {
        return false;
    }
    map.insert(key.to_owned(), now);
    true
}

fn dispatch(
    settings: &Settings,
    http: &reqwest::Client,
    kind: &'static str,
    site: &str,
    message: String,
    pct: f64,
) {
    tracing::error!(kind = kind, site = site, pct = (pct * 10.0).round() / 10.0, detail = %message, "site_capacity_alert");
    let url = settings.ops_alert_webhook_url.clone();
    if url.is_empty() {
        return;
    }
    let (http, site) = (http.clone(), site.to_owned());
    tokio::spawn(async move {
        let body = serde_json::json!({"kind": kind, "site": site, "text": message});
        if let Err(error) = http
            .post(&url)
            .timeout(Duration::from_secs(5))
            .json(&body)
            .send()
            .await
        {
            tracing::warn!(err = %error, "site_capacity_alert_delivery_failed");
        }
    });
}

pub fn notify_capacity_alerts(
    settings: &Settings,
    http: &reqwest::Client,
    alerts: &[SiteCapacity],
) {
    for cap in alerts {
        if should_send(&cap.site) {
            dispatch(
                settings,
                http,
                "capacity_warning",
                &cap.site,
                routing::alert_message(cap),
                cap.pct(),
            );
        }
    }
}

pub fn notify_ops_no_capacity(
    settings: &Settings,
    http: &reqwest::Client,
    exhausted: &routing::NoCapacity,
) {
    if !should_send("__no_capacity__") {
        return;
    }
    let (site, pct) = exhausted
        .worst
        .as_ref()
        .map_or(("none".to_owned(), 100.0), |w| (w.site.clone(), w.pct()));
    dispatch(
        settings,
        http,
        "no_capacity",
        &site,
        routing::no_capacity_message(exhausted.reason, exhausted.worst.as_ref()),
        pct,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_accepts_the_three_event_types_and_rejects_the_rest() {
        let up = json!({"type": "routing.upserted", "occurredAt": "2026-01-01T00:00:00.000Z", "keyType": "org", "keyValue": "k", "homeSite": "a"});
        assert!(matches!(parse(&up), Some(Decoded::Upsert { .. })));
        let rev = json!({"type": "routing.revoked", "occurredAt": "t", "keyType": "invite", "keyValue": "k", "reason": "x"});
        assert!(matches!(parse(&rev), Some(Decoded::Revoke { .. })));
        let cap = json!({"type": "site.capacity.reported", "occurredAt": "t", "site": "a", "usedBytes": 1, "ceilingBytes": 2});
        assert!(matches!(parse(&cap), Some(Decoded::Capacity { .. })));
        assert_eq!(parse(&json!({"type": "other", "occurredAt": "t"})), None);
        assert_eq!(
            parse(
                &json!({"type": "routing.upserted", "occurredAt": "t", "keyType": "bad", "keyValue": "k", "homeSite": "a"})
            ),
            None
        );
        assert_eq!(
            parse(
                &json!({"type": "routing.upserted", "keyType": "org", "keyValue": "k", "homeSite": "a"})
            ),
            None
        );
        assert_eq!(
            parse(
                &json!({"type": "site.capacity.reported", "occurredAt": "t", "site": "a", "usedBytes": "x", "ceilingBytes": 2})
            ),
            None
        );
    }

    #[test]
    fn alert_cooldown_suppresses_repeats() {
        assert!(should_send("unit-test-site"));
        assert!(!should_send("unit-test-site"));
    }
}

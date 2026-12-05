//! The outbox publisher, a port of `internal/kafka/outbox.go` + `internal/store/outbox_drain.go` +
//! `outbox_listen.go` (messaging-specific; the shared `bliss-outbox-worker` is NOT used because its semantics differ:
//! it holds a single-drainer advisory lock and quarantines after 600 attempts, whereas this legacy poller claims
//! `FOR UPDATE SKIP LOCKED` on every replica, retries forever (migration 0040) and quarantines only rows that can
//! never fit the broker limit).
//!
//! Behaviour intended to match legacy:
//! * wake on Postgres `NOTIFY outbox_wake` (a hint) AND every `OUTBOX_POLL_INTERVAL_MS` (default 500 ms);
//! * claim up to 500 rows `ORDER BY created_at` where `published_at IS NULL AND dead_lettered_at IS NULL AND
//!   (next_attempt_at IS NULL OR next_attempt_at <= now())`, then commit a bounded lease before producing;
//!   keep draining while batches come back full (at most 20 per wake);
//! * rows over `MAX_PAYLOAD_BYTES` are quarantined BEFORE producing (`dead_lettered_at`, `publish_error`);
//! * mark `published_at = now()` only after the broker acknowledged the batch (ack precedes mark);
//! * a whole-batch failure rolls the claim back and records `publish_attempts + 1` / `publish_error` in a SEPARATE
//!   transaction (the counter must survive the rollback); no attempt-count quarantine.
//!
//! DIFFERENCE: the Go poller also handles per-row broker rejections (`row_rejections`, `next_attempt_at` backoff).
//! `bliss_kafka::Producer::publish` reports only batch success, so that path is not reachable (REQUESTS.md,
//! SHARED-CRATE-REQUESTS). Rows already on backoff from a Go replica are still honoured by the claim predicate.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use sqlx::Row;
use sqlx::postgres::PgListener;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::events::MAX_PAYLOAD_BYTES;
use crate::metrics::{
    OUTBOX_DEAD_LETTERED_TOTAL, OUTBOX_LISTENER_UP, OUTBOX_PUBLISH_FAILURES_TOTAL,
    OUTBOX_PUBLISH_LATENCY, OUTBOX_PUBLISHED_TOTAL, OUTBOX_WAKEUPS_TOTAL,
};
use crate::slog;

pub const BATCH_SIZE: i64 = 500;
pub const MAX_DRAINS_PER_WAKE: usize = 20;
pub const PUBLISH_TIMEOUT: Duration = Duration::from_secs(10);
/// Rows are leased only long enough to cover a bounded broker operation. A crashed worker's
/// rows become claimable again without retaining a PostgreSQL transaction or row locks.
pub const PUBLISH_LEASE: Duration = Duration::from_secs(30);
pub const WAKE_CHANNEL: &str = "outbox_wake";

#[derive(Debug)]
struct Claimed {
    id: Uuid,
    topic: String,
    key: String,
    payload: String,
}

pub struct OutboxPoller {
    db: Db,
    brokers: Vec<String>,
    security: SecurityConfig,
    database_url: String,
    poll_interval: Duration,
    listen: bool,
}

impl OutboxPoller {
    pub fn new(
        db: Db,
        brokers: Vec<String>,
        security: SecurityConfig,
        database_url: String,
        poll_interval_ms: u64,
        listen: bool,
    ) -> Self {
        Self {
            db,
            brokers,
            security,
            database_url,
            poll_interval: Duration::from_millis(poll_interval_ms.max(10)),
            listen,
        }
    }

    pub fn spawn(self, shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }

    async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let wake = Arc::new(Notify::new());
        let listener = self.listen.then(|| {
            tokio::spawn(listen_loop(
                self.database_url.clone(),
                Arc::clone(&wake),
                shutdown.clone(),
            ))
        });
        let mut producers: HashMap<String, Producer> = HashMap::new();
        let mut ticker = tokio::time::interval(self.poll_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while !*shutdown.borrow() {
            let source = tokio::select! {
                _ = shutdown.changed() => continue,
                () = wake.notified() => "notify",
                _ = ticker.tick() => "poll",
            };
            metrics::counter!(OUTBOX_WAKEUPS_TOTAL, "source" => source).increment(1);
            for _ in 0..MAX_DRAINS_PER_WAKE {
                if *shutdown.borrow() {
                    break;
                }
                if self.drain(&mut producers).await < BATCH_SIZE as usize {
                    break;
                }
            }
        }
        if let Some(handle) = listener {
            handle.abort();
        }
        slog::info("outbox poller stopped", &[]);
    }

    /// One claim-publish-mark pass; the number of rows published.
    async fn drain(&self, producers: &mut HashMap<String, Producer>) -> usize {
        match self.drain_inner(producers).await {
            Ok(published) => published,
            Err(error) => {
                slog::error("outbox drain failed", &[("err", serde_json::json!(error))]);
                0
            }
        }
    }

    async fn drain_inner(
        &self,
        producers: &mut HashMap<String, Producer>,
    ) -> Result<usize, String> {
        let lease_owner = uuid::Uuid::now_v7().to_string();
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| e.to_string())?;
        let rows = sqlx::query(
            "SELECT id, topic, kafka_key, payload::text AS payload FROM outbox \
             WHERE published_at IS NULL AND dead_lettered_at IS NULL \
               AND (next_attempt_at IS NULL OR next_attempt_at <= now()) \
               AND (lease_until IS NULL OR lease_until <= now()) \
             ORDER BY created_at LIMIT $1 FOR UPDATE SKIP LOCKED",
        )
        .bind(BATCH_SIZE)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        if rows.is_empty() {
            tx.commit().await.map_err(|e| e.to_string())?;
            return Ok(0);
        }
        let mut claimed = Vec::with_capacity(rows.len());
        for row in &rows {
            claimed.push(Claimed {
                id: row.try_get("id").map_err(|e| e.to_string())?,
                topic: row.try_get("topic").map_err(|e| e.to_string())?,
                key: row.try_get("kafka_key").map_err(|e| e.to_string())?,
                payload: row.try_get("payload").map_err(|e| e.to_string())?,
            });
        }
        let (oversize, batch): (Vec<Claimed>, Vec<Claimed>) = claimed
            .into_iter()
            .partition(|row| row.payload.len() > MAX_PAYLOAD_BYTES);
        if !oversize.is_empty() {
            let ids: Vec<Uuid> = oversize.iter().map(|row| row.id).collect();
            sqlx::query(
                "UPDATE outbox SET dead_lettered_at = now(), \
                   publish_error = 'payload ' || octet_length(payload::text) || ' bytes exceeds the ' || $2::bigint || ' byte publish limit' \
                 WHERE id = ANY($1)",
            )
            .bind(&ids)
            .bind(MAX_PAYLOAD_BYTES as i64)
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
            metrics::counter!(OUTBOX_DEAD_LETTERED_TOTAL).increment(oversize.len() as u64);
            // ERROR, not warn: events a user's action produced that no consumer will ever see.
            slog::error(
                "outbox rows dead-lettered; events accepted but never published",
                &[("count", serde_json::json!(oversize.len()))],
            );
        }
        if batch.is_empty() {
            tx.commit().await.map_err(|e| e.to_string())?;
            return Ok(0);
        }

        // Commit the claim before any Kafka operation. `next_attempt_at` is the lease: a worker
        // crash leaves the row recoverable, while concurrent drainers skip it during the bounded
        // publish window. Delivery remains at-least-once; consumers deduplicate eventId.
        let batch_ids: Vec<Uuid> = batch.iter().map(|row| row.id).collect();
        sqlx::query("UPDATE outbox SET next_attempt_at = now() + $2::interval WHERE id = ANY($1)")
            .bind(&batch_ids)
            .bind(format!("{} seconds", PUBLISH_LEASE.as_secs()))
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query(
            "UPDATE outbox SET lease_owner = $2, lease_until = now() + $3::interval \
             WHERE id = ANY($1) AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(&batch_ids)
        .bind(&lease_owner)
        .bind(format!("{} seconds", PUBLISH_LEASE.as_secs()))
        .execute(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;

        // Produce per topic, in claim order (per-key order survives: one producer, hashed by key).
        let mut topics: Vec<String> = Vec::new();
        for row in &batch {
            if !topics.contains(&row.topic) {
                topics.push(row.topic.clone());
            }
        }
        let mut failure: Option<String> = None;
        for topic in &topics {
            let producer = producers.entry(topic.clone()).or_insert_with(|| {
                Producer::new(self.brokers.clone(), topic.clone(), self.security.clone())
                    .client_id("messaging-svc-outbox")
            });
            let messages: Vec<Message> = batch
                .iter()
                .filter(|row| &row.topic == topic)
                .map(|row| Message {
                    key: row.key.clone().into_bytes(),
                    value: row.payload.clone().into_bytes(),
                })
                .collect();
            match tokio::time::timeout(PUBLISH_TIMEOUT, producer.publish(&messages)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    failure = Some(error.to_string());
                    break;
                }
                Err(_) => {
                    failure = Some("publish timed out".to_owned());
                    break;
                }
            }
        }
        if let Some(error) = failure {
            // The claim is already committed. Record the failure separately so it survives the
            // network failure and make the row immediately retryable.
            metrics::counter!(OUTBOX_PUBLISH_FAILURES_TOTAL, "kind" => "batch").increment(1);
            slog::error(
                "outbox publish failed",
                &[
                    ("count", serde_json::json!(batch.len())),
                    ("err", serde_json::json!(error)),
                ],
            );
            self.record_failure(
                &batch.iter().map(|row| row.id).collect::<Vec<_>>(),
                &lease_owner,
                &error,
            )
            .await;
            return Err(error);
        }
        let ids: Vec<Uuid> = batch.iter().map(|row| row.id).collect();
        let mut completion = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| e.to_string())?;
        let latencies: Vec<f64> = sqlx::query_scalar(
            "UPDATE outbox SET published_at = now(), next_attempt_at = NULL, lease_owner = NULL, lease_until = NULL WHERE id = ANY($1) AND lease_owner = $2 \
             RETURNING EXTRACT(EPOCH FROM (now() - created_at))::float8",
        )
        .bind(&ids)
        .bind(&lease_owner)
        .fetch_all(completion.conn())
        .await
        .map_err(|e| e.to_string())?;
        // If commit fails the rows are already on the wire and stay unpublished: a later tick re-produces them
        // (at-least-once; every consumer dedups on eventId).
        completion.commit().await.map_err(|e| e.to_string())?;
        metrics::counter!(OUTBOX_PUBLISHED_TOTAL).increment(batch.len() as u64);
        for seconds in latencies {
            metrics::histogram!(OUTBOX_PUBLISH_LATENCY).record(seconds);
        }
        Ok(batch.len())
    }

    async fn record_failure(&self, ids: &[Uuid], owner: &str, error: &str) {
        let result = async {
            let mut tx = self.db.begin_system(SystemPurpose::CrossOrgWorker).await.map_err(|e| e.to_string())?;
            sqlx::query(
                "UPDATE outbox SET publish_attempts = publish_attempts + 1, publish_error = left($3, 500), next_attempt_at = now(), lease_owner = NULL, lease_until = NULL \
                 WHERE id = ANY($1) AND lease_owner = $2 AND published_at IS NULL",
            )
            .bind(ids)
            .bind(owner)
            .bind(error)
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())
        }
        .await;
        if let Err(error) = result {
            slog::error(
                "outbox attempt bookkeeping failed",
                &[("err", serde_json::json!(error))],
            );
        }
    }
}

/// `ListenOutbox`: LISTEN `outbox_wake`, reconnect with 1 s doubling backoff; the gauge says whether it is up.
async fn listen_loop(url: String, wake: Arc<Notify>, mut shutdown: watch::Receiver<bool>) {
    let mut backoff = Duration::from_secs(1);
    while !*shutdown.borrow() {
        let connected = async {
            let mut listener = PgListener::connect(&url).await?;
            listener.listen(WAKE_CHANNEL).await?;
            Ok::<_, sqlx::Error>(listener)
        }
        .await;
        match connected {
            Ok(mut listener) => {
                metrics::gauge!(OUTBOX_LISTENER_UP).set(1.0);
                backoff = Duration::from_secs(1);
                loop {
                    tokio::select! {
                        _ = shutdown.changed() => { metrics::gauge!(OUTBOX_LISTENER_UP).set(0.0); return; }
                        received = listener.recv() => match received {
                            Ok(_) => wake.notify_one(),
                            Err(error) => {
                                slog::warn(
                                    "outbox LISTEN connection lost; publishing falls back to the poll interval until it is re-established",
                                    &[("err", serde_json::json!(error.to_string()))],
                                );
                                break;
                            }
                        }
                    }
                }
                metrics::gauge!(OUTBOX_LISTENER_UP).set(0.0);
            }
            Err(error) => {
                metrics::gauge!(OUTBOX_LISTENER_UP).set(0.0);
                slog::warn(
                    "outbox LISTEN connect failed",
                    &[("err", serde_json::json!(error.to_string()))],
                );
            }
        }
        tokio::select! {
            () = tokio::time::sleep(backoff) => {}
            _ = shutdown.changed() => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_the_go_poller() {
        assert_eq!(BATCH_SIZE, 500);
        assert_eq!(MAX_DRAINS_PER_WAKE, 20);
        assert_eq!(PUBLISH_TIMEOUT, Duration::from_secs(10));
        assert!(PUBLISH_LEASE > PUBLISH_TIMEOUT);
        assert_eq!(WAKE_CHANNEL, "outbox_wake");
    }
}

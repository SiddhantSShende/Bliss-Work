//! The offline-relay presence gate: the Rust port of `app/presence.py`.
//!
//! A user is online iff `presence:u:<userId>` (a SORTED SET owned by ws-gateway; members `nodeId:connId`,
//! scores = epoch-milliseconds of the last heartbeat) holds at least one member scored within
//! `PRESENCE_STALE_MS` (70 000: three missed 20 s heartbeats plus slack, mirroring ws-gateway's
//! `presenceStaleAfter`; keep them in step). The freshness check is the whole point: an entry left by a node
//! that died must age out instead of suppressing the user's email forever.
//!
//! Legacy used `ZCOUNT key cutoff +inf`; `bliss-redis` has no `ZCOUNT`, so this reads `ZRANGEBYSCORE` over the
//! same range and tests for emptiness (identical answer; the per-user set is tiny). A `ZCOUNT` helper in
//! `bliss-redis` would be tidier (docs/migration/rust/email-worker-migration.md (section "Merged record: email-worker: requests to the lead")).
//!
//! Fails OPEN: when Redis cannot answer the user is assumed online and the email is skipped (legacy comment: a
//! lost notification is recoverable, the in-app inbox has the message). Timeouts are 2 s here (redis-py had no
//! timeout; `bliss-redis`'s 250 ms guard default would turn an ordinary slow reply into a skipped email).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bliss_redis::{Redis, RedisConfig};

use crate::ports::{BoxFuture, Presence};

pub const PRESENCE_STALE_MS: f64 = 70_000.0;

pub struct RedisPresence {
    redis: Redis,
}

impl RedisPresence {
    pub fn open(url: &str) -> Result<Self, String> {
        let redis = Redis::open(RedisConfig {
            url: url.to_owned(),
            connect_timeout: Duration::from_secs(2),
            response_timeout: Duration::from_secs(2),
        })
        .map_err(|e| e.to_string())?;
        Ok(Self { redis })
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Presence for RedisPresence {
    fn is_online(&self, user_id: String) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let cutoff = now_ms() - PRESENCE_STALE_MS;
            match self
                .redis
                .zrangebyscore(&format!("presence:u:{user_id}"), cutoff, f64::INFINITY)
                .await
            {
                Ok(members) => !members.is_empty(),
                Err(error) => {
                    tracing::warn!(user_id = %user_id, error = %error, "presence_check_failed");
                    true
                }
            }
        })
    }
}

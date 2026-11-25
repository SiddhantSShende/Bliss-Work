//! Presence in Redis, the gateway half of `services/ws-gateway/internal/store/presence.go`.
//!
//! Presence is EXPIRING, and both keys are sorted sets scored by the moment the connection was last heard from.
//! (SADD on connect / SREM on disconnect was what this used to be, and it is wrong in one very common case: a
//! SIGKILL, OOM kill, container replacement or node partition runs no deferred cleanup, so a dead node's entries
//! sat in Redis forever and the user was reported online indefinitely.) Scoring by last-heartbeat means a stale
//! entry ages out on its own and there is nothing global to sweep, so N replicas are fine; reads REAP before they
//! answer, so ordinary traffic self-heals ghosts within one poll.
//!
//! * `presence:u:<userId>`: member `<nodeId>:<connId>`, one per live socket;
//! * `presence:o:<orgId>`  : member `<userId>`, one per online member of the org.
//!
//! Under a Redis Cluster both are hash-tagged (`presence:u:{id}`), which changes how keys are NAMED.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bliss_redis::{Redis, RedisError};

/// How often a live socket re-stamps its presence entry. Sized against [`STALE_AFTER`]: 45 s inside a 120 s
/// window leaves two full beats of margin. MOVES WITH `STALE_AFTER`; changing one without the other either makes
/// live users flicker offline or leaves ghosts around for minutes.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(45);
/// How long an entry may go untouched before it is treated as dead (two missed beats plus slack).
pub const STALE_AFTER: Duration = Duration::from_secs(120);
/// Bounds the keys themselves, so an org that goes quiet leaves nothing behind. Comfortably longer than the
/// stale window: expiring a key that still has live members would drop presence for connected users.
pub const TTL: Duration = Duration::from_secs(10 * 60);
/// A heartbeat also re-arms the key TTLs on 1 beat in N. At a 45 s beat, 1-in-4 refreshes every 3 minutes
/// against a 10-minute TTL, so a whole refresh cycle can be lost to a Redis blip and the key still has 4
/// minutes left (1-in-8 was the first attempt and is WRONG: 6 minutes between refreshes leaves 4 minutes of
/// margin, so one missed cycle expires a live socket's key underneath it).
pub const TTL_REFRESH_EVERY_N: u64 = 4;

/// Whether one connection's `beat`-th heartbeat (counted from 1, per socket, never shared) also re-arms the key
/// TTLs. Its first beat always does, so a socket does not wait N beats before arming any TTL at all.
pub const fn refreshes_ttl(beat: u64) -> bool {
    beat % TTL_REFRESH_EVERY_N == 1
}

/// One Redis operation of the `presence` purpose, counted and timed (`ws_redis_ops_total`,
/// `ws_redis_op_duration_seconds`): the WSGatewayRedisSlow alert reads the latter by name.
async fn timed<T>(
    operation: impl std::future::Future<Output = Result<T, RedisError>>,
) -> Result<T, RedisError> {
    let started = std::time::Instant::now();
    let result = operation.await;
    crate::metrics::observe_redis(crate::metrics::PURPOSE_PRESENCE, started, result.is_ok());
    result
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The score below which an entry is considered dead.
pub fn stale_before(now_ms: i64) -> i64 {
    now_ms - i64::try_from(STALE_AFTER.as_millis()).unwrap_or(i64::MAX)
}

/// `<nodeId>:<connId>`.
pub fn connection_member(node_id: &str, conn_id: &str) -> String {
    format!("{node_id}:{conn_id}")
}

/// Hash-tag an id under a Redis Cluster so a user's data lands on one slot; the plain id on a single node.
pub fn tag(clustered: bool, id: &str) -> String {
    if clustered {
        format!("{{{id}}}")
    } else {
        id.to_owned()
    }
}

/// `presence:u:<userId>`.
pub fn user_key(clustered: bool, user_id: &str) -> String {
    format!("presence:u:{}", tag(clustered, user_id))
}

/// `presence:o:<orgId>`.
pub fn org_key(clustered: bool, org_id: &str) -> String {
    format!("presence:o:{}", tag(clustered, org_id))
}

#[derive(Clone)]
pub struct PresenceStore {
    redis: Arc<Redis>,
    clustered: bool,
}

impl PresenceStore {
    pub fn new(redis: Arc<Redis>, clustered: bool) -> Self {
        Self { redis, clustered }
    }

    pub fn user_key(&self, user_id: &str) -> String {
        user_key(self.clustered, user_id)
    }

    pub fn org_key(&self, org_id: &str) -> String {
        org_key(self.clustered, org_id)
    }

    /// A connection is live for `user_id`, stamped now.
    pub async fn add(&self, user_id: &str, node_id: &str, conn_id: &str) -> Result<(), RedisError> {
        timed(async {
            self.redis
                .presence_add(
                    &self.user_key(user_id),
                    now_ms(),
                    &connection_member(node_id, conn_id),
                    TTL.as_secs(),
                )
                .await
        })
        .await
    }

    /// One heartbeat. Both keys are refreshed: the org set's score is what [`PresenceStore::online_user_ids`]
    /// reaps against, so a user whose only signal was the connection-level key would age out of the org view
    /// while still connected.
    pub async fn touch(
        &self,
        org_id: &str,
        user_id: &str,
        node_id: &str,
        conn_id: &str,
        beat: u64,
    ) -> Result<(), RedisError> {
        timed(async {
            self.redis
                .presence_touch(
                    &self.user_key(user_id),
                    &self.org_key(org_id),
                    now_ms(),
                    &connection_member(node_id, conn_id),
                    user_id,
                    refreshes_ttl(beat),
                    TTL.as_secs(),
                )
                .await
        })
        .await
    }

    pub async fn remove(
        &self,
        user_id: &str,
        node_id: &str,
        conn_id: &str,
    ) -> Result<(), RedisError> {
        timed(async {
            self.redis
                .zrem(
                    &self.user_key(user_id),
                    &connection_member(node_id, conn_id),
                )
                .await
        })
        .await
    }

    /// Mark the user online within the org (idempotent). `true` only on the absent-to-present transition, so the
    /// caller broadcasts ONE `presence.online` instead of one per socket/tab.
    pub async fn add_org(&self, org_id: &str, user_id: &str) -> Result<bool, RedisError> {
        let now = now_ms();
        timed(async {
            self.redis
                .presence_add_org(
                    &self.org_key(org_id),
                    now,
                    user_id,
                    stale_before(now),
                    TTL.as_secs(),
                )
                .await
        })
        .await
    }

    /// Drop the user from the org's online set only when no live connection remains (across all nodes). `true`
    /// only on the present-to-absent transition, so the caller broadcasts ONE `presence.offline`. A user whose
    /// second tab is on a node that crashed must still go offline when they close the first, hence the reap.
    pub async fn remove_org_if_last(
        &self,
        org_id: &str,
        user_id: &str,
    ) -> Result<bool, RedisError> {
        let now = now_ms();
        let (user_key, org_key) = (self.user_key(user_id), self.org_key(org_id));
        timed(async {
            if self.clustered {
                self.redis
                    .presence_remove_org_if_last_clustered(
                        &user_key,
                        &org_key,
                        stale_before(now),
                        now,
                        user_id,
                    )
                    .await
            } else {
                self.redis
                    .presence_remove_org_if_last(&user_key, &org_key, stale_before(now), user_id)
                    .await
            }
        })
        .await
    }

    /// The user ids currently connected within an org (reap-then-read).
    pub async fn online_user_ids(&self, org_id: &str) -> Result<Vec<String>, RedisError> {
        timed(async {
            self.redis
                .presence_online_user_ids(&self.org_key(org_id), stale_before(now_ms()))
                .await
        })
        .await
    }

    /// "Which of THESE users are online". The answer is NOT filtered by the caller's org: presence for a user id
    /// you already hold is not a disclosure (you had to know the id to ask), and filtering would mean a per-user
    /// org lookup, which is precisely the cross-key read this endpoint exists to avoid.
    pub async fn online_among(&self, user_ids: &[String]) -> Result<Vec<String>, RedisError> {
        if user_ids.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<String> = user_ids.iter().map(|id| self.user_key(id)).collect();
        timed(async {
            self.redis
                .presence_online_among(&keys, user_ids, stale_before(now_ms()))
                .await
        })
        .await
    }

    /// Whether `user_id` is FRESHLY present in `org_id`'s online set (freshness, not mere membership: routing a
    /// call frame to a peer whose node died is exactly what this must refuse). Confines RTC signalling to
    /// same-org peers: a destination that is cross-org or offline is unreachable.
    pub async fn is_online_in_org(&self, org_id: &str, user_id: &str) -> Result<bool, RedisError> {
        let score = timed(self.redis.zscore(&self.org_key(org_id), user_id)).await?;
        Ok(score.is_some_and(|score| score >= stale_before(now_ms()) as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_beat_and_every_fourth_after_it_refresh_the_ttl() {
        let refreshing: Vec<u64> = (1..=13).filter(|beat| refreshes_ttl(*beat)).collect();
        assert_eq!(refreshing, [1, 5, 9, 13]);
        assert!(!refreshes_ttl(0), "beats count from 1");
    }

    #[test]
    fn the_ttl_refresh_cadence_stays_well_inside_the_expiry_window() {
        // Asserts the RELATIONSHIP, not the numbers: changing the beat or the TTL without redoing this
        // arithmetic must fail the build. The gap between refreshes must leave at least two full refresh
        // cycles inside the TTL, and the stale window must stay above two heartbeats.
        let refresh_gap = HEARTBEAT_INTERVAL * TTL_REFRESH_EVERY_N as u32;
        assert!(
            TTL >= refresh_gap * 3,
            "one lost refresh cycle must still leave margin"
        );
        assert!(
            STALE_AFTER >= HEARTBEAT_INTERVAL * 2,
            "a stale window under two beats flickers live users offline"
        );
        assert!(
            TTL > STALE_AFTER,
            "expiring a key that still has live members drops presence for connected users"
        );
    }

    #[test]
    fn stale_cutoff_is_the_stale_window_before_now() {
        assert_eq!(stale_before(1_000_000), 1_000_000 - 120_000);
    }

    #[test]
    fn keys_are_hash_tagged_only_under_a_cluster() {
        assert_eq!(user_key(false, "u1"), "presence:u:u1");
        assert_eq!(org_key(false, "o1"), "presence:o:o1");
        assert_eq!(user_key(true, "u1"), "presence:u:{u1}");
        assert_eq!(org_key(true, "o1"), "presence:o:{o1}");
        assert_eq!(connection_member("node-a", "c1"), "node-a:c1");
    }
}

//! The authorization-change watcher, the port of `Guard.Watch` / `Guard.WatchOrgs`
//! (`services/shared/authzver/authzver.go`) as used by `cmd/ws-gateway/main.go`.
//!
//! The transport is REDIS PUB/SUB, not Kafka: auth-svc publishes on `authz:changed` (payload
//! `<userId>:<version>`) the moment a holder's role, standing or ownership changes, and on `orgsusp:changed`
//! (payload `<orgId>:1` suspended / `<orgId>:0` restored) when an organization's subscription flips.
//!
//! * `authz:changed`: every connection of that user holding a token whose authorization version is OLDER than
//!   the announced one is closed at once ("authorization changed"). A connection already at or past the version
//!   (it renewed after the change) is untouched: this is what makes the announcement idempotent (a repeat, or
//!   an announcement that arrives after the renewal, closes nothing).
//! * `orgsusp:changed` with `:1`: every connection of the org is closed at once; a restore (`:0`) does nothing
//!   (the handshake already refuses a reconnect while the flag stands, and a restore needs no action).
//! * Announcements are at-most-once. The per-ping-tick authorization re-check in the socket loop is the
//!   BACKSTOP: a missed announcement costs at most one ping interval, and a Redis outage that hides the
//!   announcement also makes the tick fail closed for administrators. This watcher is the fast path that stops a
//!   revoked user keeping access merely because they have not sent a ping yet.
//! * A dropped subscription reconnects with a bounded backoff; while it is down the backstop applies.
//!
//! Counted as `ws_authz_announcement_closes_total` (separate from `ws_authz_closes_total`, which counts the
//! tick backstop) so an alert can tell the fast path from the backstop.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use bliss_redis::Redis;
use tokio::sync::watch;

use crate::gateway::Hub;
use crate::ws_metrics;

pub const USER_CHANNEL: &str = "authz:changed";
pub const ORG_CHANNEL: &str = "orgsusp:changed";

const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// `<userId>:<version>`; the version is everything after the LAST colon and must be a positive integer.
pub fn parse_announcement(payload: &str) -> Option<(&str, i64)> {
    let index = payload.rfind(':')?;
    if index == 0 {
        return None;
    }
    let version: i64 = payload[index + 1..].parse().ok()?;
    (version >= 1).then_some((&payload[..index], version))
}

/// `<orgId>:1` (suspended) or `<orgId>:0` (restored); anything else is not an announcement.
pub fn parse_org_announcement(payload: &str) -> Option<(&str, bool)> {
    let index = payload.rfind(':')?;
    if index == 0 || index != payload.len() - 2 {
        return None;
    }
    match &payload[index + 1..] {
        "1" => Some((&payload[..index], true)),
        "0" => Some((&payload[..index], false)),
        _ => None,
    }
}

/// What an announcement asks the hub to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Action<'a> {
    CloseUserBelow { user_id: &'a str, version: i64 },
    CloseOrg { org_id: &'a str },
    Ignore,
}

pub fn classify<'a>(channel: &str, payload: &'a str) -> Action<'a> {
    match channel {
        USER_CHANNEL => match parse_announcement(payload) {
            Some((user_id, version)) => Action::CloseUserBelow { user_id, version },
            None => Action::Ignore,
        },
        ORG_CHANNEL => match parse_org_announcement(payload) {
            Some((org_id, true)) => Action::CloseOrg { org_id },
            _ => Action::Ignore,
        },
        _ => Action::Ignore,
    }
}

async fn apply(hub: &Hub, channel: &str, payload: &str) {
    match classify(channel, payload) {
        Action::CloseUserBelow { user_id, version } => {
            let closed = hub.close_user_below(user_id, version).await;
            if closed > 0 {
                ws_metrics::authz_announcement_closes(closed as u64);
                tracing::info!(user = %user_id, version, sockets = closed, "closed socket(s): authorization changed");
            }
        }
        Action::CloseOrg { org_id } => {
            let closed = hub.close_org(org_id).await;
            if closed > 0 {
                tracing::info!(org = %org_id, sockets = closed, "closed socket(s): organization suspended");
            }
        }
        Action::Ignore => {}
    }
}

/// Run until `shutdown`. `redis` is the AUTHORIZATION Redis (the one the guard reads), `None` when the guard is
/// disabled (development without Redis): then there is nothing to watch, as in Go.
pub fn spawn(
    redis: Option<Arc<Redis>>,
    hub: Arc<Hub>,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Some(redis) = redis else {
            return;
        };
        let mut attempt = 0u32;
        while !*shutdown.borrow() {
            let mut subscription = match redis.subscribe(&[USER_CHANNEL, ORG_CHANNEL]).await {
                Ok(subscription) => {
                    attempt = 0;
                    tracing::info!("authorization announcement watcher subscribed");
                    subscription
                }
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = RECONNECT_BASE
                        .saturating_mul(1u32 << attempt.min(5))
                        .min(RECONNECT_MAX);
                    tracing::warn!(error = %error, delay_s = delay.as_secs(), "authorization announcement subscribe failed; the ping-tick re-check is the backstop");
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = shutdown.changed() => {}
                    }
                    continue;
                }
            };
            loop {
                tokio::select! {
                    _ = shutdown.changed() => {
                        if *shutdown.borrow() {
                            return;
                        }
                    }
                    message = subscription.next() => match message {
                        Some((channel, payload)) => apply(&hub, &channel, &payload).await,
                        None => {
                            tracing::warn!("authorization announcement subscription ended; reconnecting");
                            break;
                        }
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(RECONNECT_BASE) => {}
                _ = shutdown.changed() => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_announcement_is_the_id_and_a_positive_version_after_the_last_colon() {
        assert_eq!(parse_announcement("u1:7"), Some(("u1", 7)));
        assert_eq!(
            parse_announcement("a:b:12"),
            Some(("a:b", 12)),
            "split on the LAST colon"
        );
        assert_eq!(parse_announcement("u1:0"), None, "versions start at 1");
        assert_eq!(parse_announcement("u1:-3"), None);
        assert_eq!(parse_announcement("u1:x"), None);
        assert_eq!(
            parse_announcement(":5"),
            None,
            "an empty user id is not an announcement"
        );
        assert_eq!(parse_announcement("nocolon"), None);
        assert_eq!(parse_announcement(""), None);
        assert_eq!(parse_announcement("u1:"), None);
    }

    #[test]
    fn an_org_announcement_is_the_id_and_exactly_one_flag_character() {
        assert_eq!(parse_org_announcement("o1:1"), Some(("o1", true)));
        assert_eq!(parse_org_announcement("o1:0"), Some(("o1", false)));
        assert_eq!(parse_org_announcement("o1:2"), None);
        assert_eq!(
            parse_org_announcement("o1:10"),
            None,
            "the flag is exactly one character"
        );
        assert_eq!(parse_org_announcement(":1"), None);
        assert_eq!(parse_org_announcement("o1"), None);
        assert_eq!(parse_org_announcement("o1:"), None);
    }

    #[test]
    fn only_a_suspension_closes_an_org_and_only_a_valid_version_closes_a_user() {
        assert_eq!(
            classify(USER_CHANNEL, "u1:4"),
            Action::CloseUserBelow {
                user_id: "u1",
                version: 4
            }
        );
        assert_eq!(classify(USER_CHANNEL, "garbage"), Action::Ignore);
        assert_eq!(
            classify(ORG_CHANNEL, "o1:1"),
            Action::CloseOrg { org_id: "o1" }
        );
        assert_eq!(
            classify(ORG_CHANNEL, "o1:0"),
            Action::Ignore,
            "a restore needs no action"
        );
        assert_eq!(classify("something:else", "u1:4"), Action::Ignore);
    }

    #[tokio::test]
    async fn a_user_announcement_closes_only_connections_holding_an_older_version() {
        use crate::gateway::{Connection, Principal};
        use std::sync::atomic::{AtomicI64, Ordering};
        let hub = Hub::new();
        let make = |conn: &str, version: i64| {
            let (outbound, _receiver) = tokio::sync::mpsc::channel(4);
            let connection = Connection {
                conn_id: conn.to_owned(),
                principal: Principal {
                    user_id: "u1".to_owned(),
                    org_id: "o1".to_owned(),
                    session_id: None,
                },
                outbound,
                close: Default::default(),
                authz_version: Arc::new(AtomicI64::new(version)),
            };
            (connection.close.clone(), connection)
        };
        let (old_close, old) = make("old", 3);
        let (new_close, renewed) = make("renewed", 5);
        assert!(hub.add(old, 10, 10).await);
        assert!(hub.add(renewed, 10, 10).await);
        assert_eq!(
            hub.close_user_below("u1", 5).await,
            1,
            "the connection already at version 5 is untouched"
        );
        assert_eq!(old_close.requested().await, "authorization changed");
        // Idempotent: repeating the announcement closes the same (already signalled) connection but never the renewed one.
        assert_eq!(hub.close_user_below("u1", 5).await, 1);
        assert_eq!(hub.close_user_below("nobody", 9).await, 0);
        let _ = (new_close, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn an_org_suspension_closes_every_connection_of_that_org_only() {
        use crate::gateway::{Connection, Principal};
        let hub = Hub::new();
        let make = |user: &str, org: &str| {
            let (outbound, _receiver) = tokio::sync::mpsc::channel(4);
            let connection = Connection {
                conn_id: format!("c-{user}"),
                principal: Principal {
                    user_id: user.to_owned(),
                    org_id: org.to_owned(),
                    session_id: None,
                },
                outbound,
                close: Default::default(),
                authz_version: Default::default(),
            };
            (connection.close.clone(), connection)
        };
        let (a_close, a) = make("a", "org-1");
        let (_b_close, b) = make("b", "org-2");
        let (c_close, c) = make("c", "org-1");
        for connection in [a, b, c] {
            assert!(hub.add(connection, 10, 10).await);
        }
        assert_eq!(hub.close_org("org-1").await, 2);
        assert_eq!(a_close.requested().await, "organization suspended");
        assert_eq!(c_close.requested().await, "organization suspended");
        assert_eq!(hub.close_org("org-9").await, 0);
    }

    #[tokio::test]
    async fn the_first_close_reason_wins_and_a_request_before_the_wait_is_not_lost() {
        let closer = crate::gateway::Closer::default();
        closer.request("session revoked");
        closer.request("authorization changed");
        assert_eq!(closer.requested().await, "session revoked");
    }
}

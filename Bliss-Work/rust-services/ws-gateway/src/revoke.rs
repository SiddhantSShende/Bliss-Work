//! Session-revocation consumer, the port of `internal/revoke/consumer.go`.
//!
//! auth-svc publishes `session.revoked {userId, sessionId}` on `auth.events`; every gateway node must close
//! the sockets of that session. Each node uses its OWN consumer group (`ws-gateway-session-revoke-<nodeId>`):
//! the event is a broadcast to all nodes, not work to share, and the group starts at the END of the topic
//! (a revocation from before this node started is moot: its sockets did not exist).
//!
//! Handling: an unparseable event or any other type is ignored; a revocation without userId or sessionId is
//! logged and ignored; otherwise the node closes the matching sockets via [`SessionCloser`] and counts
//! `ws_session_revoke_events_total` / `ws_session_revoke_disconnects_total`. The offset is committed after the
//! handler (the handler is idempotent).
//!
//! The gateway's `Hub` must implement [`SessionCloser`]: it currently has no way to close a single connection
//! (a connection is only an outbound queue). That belongs to the gateway-side port.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bliss_kafka::consumer::Consumer;
use bliss_kafka::security::SecurityConfig;
use serde::Deserialize;
use tokio::sync::watch;

pub const TOPIC: &str = "auth.events";
pub const EVENTS_TOTAL: &str = "ws_session_revoke_events_total";
pub const DISCONNECTS_TOTAL: &str = "ws_session_revoke_disconnects_total";

/// What the gateway hub offers: close every socket of `(user, session)` and say how many were closed.
pub trait SessionCloser: Send + Sync + 'static {
    fn close_session(&self, user_id: &str, session_id: &str) -> impl Future<Output = usize> + Send;
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct RevokeEvent {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(rename = "userId", default)]
    user_id: String,
    #[serde(rename = "sessionId", default)]
    session_id: String,
}

/// What to do with one `auth.events` payload.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Ignore,
    /// Not JSON / wrong shape: logged, not retried.
    Unparseable,
    /// `session.revoked` lacking an id: logged, ignored.
    Incomplete,
    Close {
        user_id: String,
        session_id: String,
    },
}

pub fn classify(raw: &[u8]) -> Action {
    let Ok(event) = serde_json::from_slice::<RevokeEvent>(raw) else {
        return Action::Unparseable;
    };
    if event.kind != "session.revoked" {
        return Action::Ignore;
    }
    if event.user_id.is_empty() || event.session_id.is_empty() {
        return Action::Incomplete;
    }
    Action::Close {
        user_id: event.user_id,
        session_id: event.session_id,
    }
}

/// The per-node consumer group id.
pub fn group_id(node_id: &str) -> String {
    format!("ws-gateway-session-revoke-{node_id}")
}

async fn handle<C: SessionCloser>(closer: &C, raw: &[u8]) {
    match classify(raw) {
        Action::Ignore => {}
        Action::Unparseable => tracing::warn!("skip unparseable auth event"),
        Action::Incomplete => {
            tracing::warn!("session.revoked event missing userId/sessionId; ignoring")
        }
        Action::Close {
            user_id,
            session_id,
        } => {
            let closed = closer.close_session(&user_id, &session_id).await;
            metrics::counter!(EVENTS_TOTAL).increment(1);
            if closed > 0 {
                metrics::counter!(DISCONNECTS_TOTAL).increment(closed as u64);
                tracing::info!(user = %user_id, session = %session_id, sockets = closed, "closed socket(s) for revoked session");
            }
        }
    }
}

/// Run until `shutdown`. Connect and read failures retry every second (as Go does).
pub fn spawn<C: SessionCloser>(
    closer: Arc<C>,
    brokers: Vec<String>,
    node_id: String,
    security: SecurityConfig,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        metrics::counter!(EVENTS_TOTAL).increment(0);
        metrics::counter!(DISCONNECTS_TOTAL).increment(0);
        let group = group_id(&node_id);
        tracing::info!(topic = TOPIC, group = %group, "session-revocation consumer started");
        while !*shutdown.borrow() {
            let consumer = match Consumer::with_offset_reset(
                &brokers,
                &group,
                &[TOPIC],
                security.clone(),
                "latest",
            ) {
                Ok(consumer) => consumer,
                Err(error) => {
                    tracing::error!(error = %error, "kafka read failed");
                    if wait(&mut shutdown, Duration::from_secs(1)).await {
                        break;
                    }
                    continue;
                }
            };
            loop {
                let batch = tokio::select! {
                    _ = shutdown.changed() => break,
                    result = consumer.recv_batch(100, Duration::from_millis(250)) => result,
                };
                let batch = match batch {
                    Ok(batch) => batch,
                    Err(error) => {
                        tracing::error!(error = %error, "kafka read failed");
                        let _ = wait(&mut shutdown, Duration::from_secs(1)).await;
                        break;
                    }
                };
                for message in &batch {
                    if let Some(payload) = message.payload.as_deref() {
                        handle(closer.as_ref(), payload).await;
                    }
                    if let Err(error) =
                        consumer.commit_offset(&message.topic, message.partition, message.offset)
                    {
                        tracing::warn!(partition = message.partition, offset = message.offset, error = %error, "kafka commit failed; event will be re-read");
                    }
                }
                if *shutdown.borrow() {
                    break;
                }
            }
        }
        tracing::info!("session-revocation consumer stopped");
    })
}

async fn wait(shutdown: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(delay) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_session_revocations_close_sockets() {
        assert_eq!(
            classify(br#"{"type":"session.revoked","userId":"u","sessionId":"s"}"#),
            Action::Close {
                user_id: "u".into(),
                session_id: "s".into()
            }
        );
        assert_eq!(
            classify(br#"{"type":"session.revoked","userId":"u"}"#),
            Action::Incomplete
        );
        assert_eq!(
            classify(br#"{"type":"session.revoked","sessionId":"s"}"#),
            Action::Incomplete
        );
        assert_eq!(
            classify(br#"{"type":"user.created","userId":"u","sessionId":"s"}"#),
            Action::Ignore
        );
        assert_eq!(classify(b"not json"), Action::Unparseable);
        assert_eq!(classify(b"[1]"), Action::Unparseable);
    }

    #[test]
    fn each_node_has_its_own_group() {
        assert_eq!(group_id("n1"), "ws-gateway-session-revoke-n1");
        assert_ne!(group_id("n1"), group_id("n2"));
    }
}

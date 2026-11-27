use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc};

pub const SEND_QUEUE_CAPACITY: usize = 64;
pub const PING_INTERVAL: Duration = Duration::from_secs(20);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
pub const HELLO_MIN_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Principal {
    pub user_id: String,
    pub org_id: String,
    pub session_id: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClientFrame {
    /// A frame with no `type` is accepted and ignored (Go decodes it as the empty type), not "malformed".
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub last_seen_seq: Option<i64>,
    #[serde(default)]
    pub caps: Vec<String>,
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub conversation_id: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub message_ids: Vec<String>,
    // rtc.* discriminants
    #[serde(default)]
    pub to_user_id: String,
    #[serde(default)]
    pub offer_id: String,
    #[serde(default)]
    pub sdp: String,
    #[serde(default)]
    pub candidate: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub resume_from_chunk_index: Option<i64>,
    // typing discriminants
    #[serde(default)]
    pub state: String,
    // call discriminants
    #[serde(default)]
    pub call_id: String,
    #[serde(default)]
    pub media: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReadyFrame {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub user_id: String,
    pub org_id: String,
}

impl ReadyFrame {
    pub fn for_principal(principal: &Principal) -> Self {
        Self {
            kind: "ready",
            user_id: principal.user_id.clone(),
            org_id: principal.org_id.clone(),
        }
    }
}

pub type Outbound = mpsc::Sender<Vec<u8>>;

#[derive(Clone)]
pub struct Connection {
    pub conn_id: String,
    pub principal: Principal,
    pub outbound: Outbound,
    /// Signalled by the hub (session revocation, authorization change, org suspension); the socket loop closes
    /// on it with the recorded reason.
    pub close: Arc<Closer>,
    /// The authorization version of the token this connection currently holds (`av`; 0 when absent). Updated on
    /// every accepted renewal; [`Hub::close_user_below`] closes connections holding an older one.
    pub authz_version: Arc<std::sync::atomic::AtomicI64>,
}

/// The close reason for a connection shed because its outbound queue was full. The socket loop maps it to code 1011
/// (as Go does); every other hub-initiated reason closes with 1008.
pub const SEND_BUFFER_FULL: &str = "send buffer full";

/// A close request with the reason the socket is closed with. `notify_one` stores a permit, so a request made
/// before the loop awaits is not lost.
#[derive(Default)]
pub struct Closer {
    notify: tokio::sync::Notify,
    reason: std::sync::Mutex<&'static str>,
}

impl Closer {
    /// Ask the socket to close with `reason` (the first reason wins).
    pub fn request(&self, reason: &'static str) {
        {
            let mut current = self
                .reason
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if current.is_empty() {
                *current = reason;
            }
        }
        self.notify.notify_one();
    }

    pub async fn requested(&self) -> &'static str {
        self.notify.notified().await;
        let reason = *self
            .reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if reason.is_empty() { "closed" } else { reason }
    }
}

pub struct Hub {
    users: Arc<Mutex<HashMap<String, HashMap<String, Connection>>>>,
    total: std::sync::atomic::AtomicUsize,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Self {
            users: Arc::new(Mutex::new(HashMap::new())),
            total: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub async fn add(&self, connection: Connection, max_total: usize, max_per_user: usize) -> bool {
        let mut users = self.users.lock().await;
        if max_total > 0 && self.total.load(std::sync::atomic::Ordering::SeqCst) >= max_total {
            return false;
        }
        let conns = users
            .entry(connection.principal.user_id.clone())
            .or_default();
        if conns.contains_key(&connection.conn_id)
            || (max_per_user > 0 && conns.len() >= max_per_user)
        {
            return false;
        }
        conns.insert(connection.conn_id.clone(), connection);
        self.total.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        true
    }

    pub async fn remove(&self, principal: &Principal, conn_id: &str) {
        let mut users = self.users.lock().await;
        let remove_user = if let Some(conns) = users.get_mut(&principal.user_id) {
            if conns.remove(conn_id).is_some() {
                self.total.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
            conns.is_empty()
        } else {
            false
        };
        if remove_user {
            users.remove(&principal.user_id);
        }
    }

    pub fn count(&self) -> usize {
        self.total.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Ask every connection of `user_id` that was opened by `session_id` to close; returns how many were
    /// signalled. An empty session id matches nothing: a token minted before the `sid` claim existed has no
    /// session to target and is reached only by its own expiry.
    pub async fn close_session_connections(&self, user_id: &str, session_id: &str) -> usize {
        if session_id.is_empty() {
            return 0;
        }
        let users = self.users.lock().await;
        let Some(conns) = users.get(user_id) else {
            return 0;
        };
        let mut signalled = 0;
        for connection in conns.values() {
            if connection.principal.session_id.as_deref() == Some(session_id) {
                connection.close.request("session revoked");
                signalled += 1;
            }
        }
        signalled
    }

    /// Close every connection of `user_id` whose token carries an authorization version OLDER than `version`:
    /// auth-svc announced that the holder's role, standing or ownership changed, so the socket must not
    /// continue under the old claims. Connections already at or past the announced version are untouched.
    pub async fn close_user_below(&self, user_id: &str, version: i64) -> usize {
        let users = self.users.lock().await;
        let Some(conns) = users.get(user_id) else {
            return 0;
        };
        let mut closed = 0;
        for connection in conns.values() {
            if connection
                .authz_version
                .load(std::sync::atomic::Ordering::SeqCst)
                < version
            {
                connection.close.request("authorization changed");
                closed += 1;
            }
        }
        closed
    }

    /// Close every connection of an organization (its subscription was suspended).
    pub async fn close_org(&self, org_id: &str) -> usize {
        let users = self.users.lock().await;
        let mut closed = 0;
        for conns in users.values() {
            for connection in conns.values() {
                if connection.principal.org_id == org_id {
                    connection.close.request("organization suspended");
                    closed += 1;
                }
            }
        }
        closed
    }

    pub async fn close_all(&self) {
        self.users.lock().await.clear();
        self.total.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    pub async fn deliver_to_user(&self, user_id: &str, payload: &[u8]) -> usize {
        let mut users = self.users.lock().await;
        let mut accepted = 0;
        let mut removed = 0;
        let mut remove_user = false;
        if let Some(conns) = users.get_mut(user_id) {
            conns.retain(|_, conn| {
                // Queued messages on the connection's outbound buffer at enqueue time.
                crate::ws_metrics::send_buffer_depth(
                    (conn.outbound.max_capacity() - conn.outbound.capacity()) as f64,
                );
                match conn.outbound.try_send(payload.to_vec()) {
                    Ok(()) => {
                        accepted += 1;
                        true
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        removed += 1;
                        false
                    }
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        // A slow consumer is shed rather than allowed to hold up everyone else. Tell its socket loop
                        // too (Go closes with 1011 "send buffer full"): dropping it from the map alone left the
                        // socket open until its receiver happened to drain, with no close frame for the client.
                        crate::ws_metrics::connection_shed();
                        conn.close.request(SEND_BUFFER_FULL);
                        removed += 1;
                        false
                    }
                }
            });
            remove_user = conns.is_empty();
        }
        if remove_user {
            users.remove(user_id);
        }
        self.total
            .fetch_sub(removed, std::sync::atomic::Ordering::SeqCst);
        accepted
    }

    pub async fn broadcast(
        &self,
        org_id: &str,
        payload: &[u8],
        exclude: Option<&HashSet<String>>,
    ) -> usize {
        let mut users = self.users.lock().await;
        let mut accepted = 0;
        let mut removed = 0;
        let mut empty_users = Vec::new();
        for (user_id, conns) in users.iter_mut() {
            if exclude.is_some_and(|excluded| excluded.contains(user_id)) {
                continue;
            }
            conns.retain(|_, conn| {
                if conn.principal.org_id != org_id {
                    return true;
                }
                crate::ws_metrics::send_buffer_depth(
                    (conn.outbound.max_capacity() - conn.outbound.capacity()) as f64,
                );
                match conn.outbound.try_send(payload.to_vec()) {
                    Ok(()) => {
                        accepted += 1;
                        true
                    }
                    Err(error) => {
                        if matches!(error, mpsc::error::TrySendError::Full(_)) {
                            crate::ws_metrics::connection_shed();
                            conn.close.request(SEND_BUFFER_FULL);
                        }
                        removed += 1;
                        false
                    }
                }
            });
            if conns.is_empty() {
                empty_users.push(user_id.clone());
            }
        }
        for user_id in empty_users {
            users.remove(&user_id);
        }
        self.total
            .fetch_sub(removed, std::sync::atomic::Ordering::SeqCst);
        accepted
    }
}

impl crate::revoke::SessionCloser for Hub {
    async fn close_session(&self, user_id: &str, session_id: &str) -> usize {
        self.close_session_connections(user_id, session_id).await
    }
}

pub fn parse_bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let value = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

pub fn allowed_origin(configured_origin: &str, origin: &str) -> bool {
    if origin.eq_ignore_ascii_case("null")
        || origin
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
        || origin
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("app://"))
    {
        return true;
    }

    fn normalized_origin(value: &str) -> Option<String> {
        let uri: http::Uri = value.parse().ok()?;
        let scheme = uri.scheme_str()?;
        let authority = uri.authority()?;
        if authority.as_str().contains('@')
            || uri
                .path_and_query()
                .is_some_and(|path| path.as_str() != "/" && path.as_str() != "")
        {
            return None;
        }
        Some(format!("{scheme}://{authority}"))
    }

    let Some(normalized) = normalized_origin(origin) else {
        return false;
    };
    if normalized_origin(configured_origin).as_deref() == Some(normalized.as_str()) {
        return true;
    }
    if configured_origin.starts_with("https://") {
        return false;
    }

    let Some((scheme, authority)) = normalized.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let host_port = authority.to_ascii_lowercase();
    let (host, port) = match host_port.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (host_port.as_str(), None),
    };
    matches!(host, "localhost" | "127.0.0.1")
        && port.is_none_or(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_policy_matches_legacy_allowlist() {
        let production = "https://app.example.com";
        assert!(allowed_origin(production, production));
        assert!(allowed_origin(production, "null"));
        assert!(allowed_origin(production, "file://"));
        assert!(!allowed_origin(production, "https://evil-app.example.com"));
        assert!(!allowed_origin(
            production,
            "https://app.example.com.evil.test"
        ));
        assert!(!allowed_origin(production, "https://app.example.com/path"));
        assert!(!allowed_origin(production, ""));

        let development = "http://localhost:5173";
        assert!(allowed_origin(development, "http://127.0.0.1:3000"));
        assert!(!allowed_origin(development, "http://localhost:not-a-port"));
        assert!(!allowed_origin(
            "https://app.example.com",
            "http://localhost:5173"
        ));
    }

    #[test]
    fn bearer_scheme_is_case_insensitive() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("authorization", "bEaReR token".parse().unwrap());
        assert_eq!(parse_bearer(&headers), Some("token"));
    }

    #[tokio::test]
    async fn hub_enforces_caps_and_repeated_removal_does_not_underflow() {
        let hub = Hub::new();
        let principal = Principal {
            user_id: "u1".to_owned(),
            org_id: "o1".to_owned(),
            session_id: None,
        };
        let (sender, _receiver) = mpsc::channel(SEND_QUEUE_CAPACITY);
        assert!(
            hub.add(
                Connection {
                    conn_id: "c1".to_owned(),
                    principal: principal.clone(),
                    outbound: sender,
                    close: Default::default(),
                    authz_version: Default::default(),
                },
                1,
                1,
            )
            .await
        );
        let (sender, _receiver) = mpsc::channel(SEND_QUEUE_CAPACITY);
        assert!(
            !hub.add(
                Connection {
                    conn_id: "c2".to_owned(),
                    principal: principal.clone(),
                    outbound: sender,
                    close: Default::default(),
                    authz_version: Default::default(),
                },
                1,
                1,
            )
            .await
        );
        hub.remove(&principal, "c1").await;
        hub.remove(&principal, "c1").await;
        assert_eq!(hub.count(), 0);
    }

    #[tokio::test]
    async fn broadcast_is_tenant_scoped_and_sheds_full_queues() {
        let hub = Hub::new();
        let (sender_one, mut receiver_one) = mpsc::channel(1);
        let (sender_two, mut receiver_two) = mpsc::channel(1);
        for (user_id, org_id, conn_id, outbound) in [
            ("u1", "org-a", "a", sender_one),
            ("u2", "org-b", "b", sender_two),
        ] {
            assert!(
                hub.add(
                    Connection {
                        conn_id: conn_id.to_owned(),
                        principal: Principal {
                            user_id: user_id.to_owned(),
                            org_id: org_id.to_owned(),
                            session_id: None,
                        },
                        outbound,
                        close: Default::default(),
                        authz_version: Default::default(),
                    },
                    10,
                    10,
                )
                .await
            );
        }
        assert_eq!(hub.broadcast("org-a", b"event", None).await, 1);
        assert_eq!(
            receiver_one.recv().await.as_deref(),
            Some(b"event".as_slice())
        );
        assert!(receiver_two.try_recv().is_err());
        assert_eq!(hub.count(), 2);

        assert_eq!(hub.broadcast("org-a", b"full", None).await, 1);
        assert_eq!(hub.broadcast("org-a", b"overflow", None).await, 0);
        assert_eq!(hub.count(), 1);
    }
}

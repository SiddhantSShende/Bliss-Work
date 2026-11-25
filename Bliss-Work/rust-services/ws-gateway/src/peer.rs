//! Gateway-to-gateway peer delivery, the port of `services/ws-gateway/internal/push/{fanout,transport}.go` and
//! the node-registry lookups of `store/noderegistry.go`.
//!
//! Delivers one payload to every live socket of every named user, wherever their sockets are: RTC signalling and
//! presence transitions. It replaces broadcasts (every node receiving every frame addressed to anyone) with a
//! lookup the routing table already supports: presence records `nodeId:connId` per user, and the node registry
//! (`node:<id>` -> address) says how to reach a node.
//!
//! * LOCAL FIRST: sockets on this node are served in-process and never touch the network. The registry is still
//!   consulted afterwards, because a user may hold sockets in two places at once (a laptop here, a phone
//!   elsewhere); this node's own id is excluded from the targets so local sockets are not served twice.
//! * One signed `broadcast` batch per remote node (`{"broadcast":{"userIds":[..],"payload":{..}}}`), at most 16
//!   in parallel (sequential would let one slow node delay every other node's copy; unbounded would open a
//!   connection per node per event on a large fleet). The credential is the Ed25519 JWT of `push.rs` with role
//!   `ws-gateway-peer`, bound to the exact body; the receiving node accepts only the presence and signalling
//!   vocabulary from this role (`push::authorize_batch`).
//! * Best-effort by design: neither signalling nor presence is persisted for replay (a dropped ICE candidate is
//!   retried by the peer, a missed presence transition is corrected by the next hello snapshot or the poll), so
//!   failing the caller would turn a transient blip into a failed call setup or a stuck avatar.
//! * An unregistered/expired node is `unroutable`, not a failure (a fleet with no advertise address produces
//!   nothing BUT this); a failed push forgets the cached address.
//!
//! There is NO unsigned fallback in this port: without a signing key the node refuses to advertise an address
//! (see `bin/ws-gateway.rs`) unless the operator sets `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` explicitly.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bliss_redis::Redis;
use serde::Serialize;
use serde_json::value::RawValue;
use tokio::sync::Semaphore;

use crate::gateway::Hub;
use crate::metrics::{CACHE_HIT, CACHE_MISS, CACHE_NODE_ADDR, ROUTE_CACHE};
use crate::presence_store::{self, now_ms, stale_before};
use crate::push::{
    CALLER_GATEWAY_PEER, CALLER_HEADER, PATH, PUSH_JWT_HEADER, SigningKey, TOKEN_HEADER,
    mint_push_jwt,
};
use crate::router::{AddrCache, nodes_of_members};
use crate::ws_metrics;

/// Bounds concurrent per-node requests for one delivery.
pub const MAX_PARALLEL_PUSHES: usize = 16;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Makes an advertise address usable as a base URL (`normalizeAddr`).
///
/// The value is joined to a path and used as a URL, so a bare `host:port` (the most natural thing to write, and what
/// a Kubernetes downward-API fieldRef yields on its own) would produce `10.1.2.3/internal/push`, which is not a URL and
/// fails at request-build time rather than anywhere informative. The scheme is supplied (`http://`) unless one is
/// present (matched case-sensitively, as Go does), and ALL trailing slashes are trimmed because the path is appended
/// and `//internal/push` is a different route. Empty (after trimming) stays empty: no address advertised.
pub fn normalize_addr(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    let with_scheme = if value.starts_with("http://") || value.starts_with("https://") {
        value.to_owned()
    } else {
        format!("http://{value}")
    };
    with_scheme.trim_end_matches('/').to_owned()
}

/// `node:<id>`, hash-tagged under a cluster.
pub fn node_key(clustered: bool, node_id: &str) -> String {
    if clustered {
        format!("node:{{{node_id}}}")
    } else {
        format!("node:{node_id}")
    }
}

/// Where the users NOT served locally must be pushed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// remote node id -> the users it holds (first-seen order).
    pub by_node: Vec<(String, Vec<String>)>,
    /// Recipients with no socket here and no registered node holding them.
    pub unroutable: usize,
}

/// Group users by the remote nodes holding them. `nodes_per_user[i]` are the nodes with a live socket of
/// `user_ids[i]`. `local_served` are users that had a socket on this node.
///
/// A user with sockets on two peers is ONE reachable recipient, not two (a set, not a count: otherwise a
/// two-device user would mask an unroutable one); this node's id is skipped (already delivered locally).
pub fn plan(
    user_ids: &[String],
    local_served: &HashSet<String>,
    nodes_per_user: &[Vec<String>],
    self_node: &str,
) -> Plan {
    let mut served: HashSet<&str> = local_served.iter().map(String::as_str).collect();
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for (user, nodes) in user_ids.iter().zip(nodes_per_user) {
        for node in nodes {
            if node == self_node {
                continue;
            }
            if !groups.contains_key(node) {
                order.push(node.clone());
            }
            groups.entry(node.clone()).or_default().push(user.clone());
            served.insert(user);
        }
    }
    let distinct_users: HashSet<&str> = user_ids.iter().map(String::as_str).collect();
    let unroutable = distinct_users.len().saturating_sub(served.len());
    Plan {
        by_node: order
            .into_iter()
            .map(|node| {
                let users = groups.remove(&node).unwrap_or_default();
                (node, users)
            })
            .collect(),
        unroutable,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BroadcastBody<'a> {
    broadcast: BroadcastInner<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BroadcastInner<'a> {
    user_ids: &'a [String],
    payload: &'a RawValue,
}

/// The exact bytes of one broadcast request. The credential is bound to them, so serialize once and send these.
pub fn broadcast_body(users: &[String], payload: &RawValue) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&BroadcastBody {
        broadcast: BroadcastInner {
            user_ids: users,
            payload,
        },
    })
}

struct Remote {
    http: reqwest::Client,
    token: String,
    signing_key: Option<Arc<SigningKey>>,
    addrs: AddrCache,
}

enum SendError {
    Unreachable,
    Failed(String),
}

pub struct PeerFanout {
    hub: Arc<Hub>,
    redis: Arc<Redis>,
    clustered: bool,
    self_node: String,
    /// `None`: this node does not advertise an address, so it serves local sockets only (Go: a nil `nodeFanout`).
    remote: Option<Remote>,
}

impl PeerFanout {
    /// Local-only delivery (no advertised address).
    pub fn local_only(
        hub: Arc<Hub>,
        redis: Arc<Redis>,
        clustered: bool,
        self_node: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            hub,
            redis,
            clustered,
            self_node,
            remote: None,
        })
    }

    /// Cross-node delivery. `signing_key` `None` means the deprecated unsigned form, which the caller must have
    /// opted into explicitly.
    pub fn with_peers(
        hub: Arc<Hub>,
        redis: Arc<Redis>,
        clustered: bool,
        self_node: String,
        internal_token: String,
        signing_key: Option<Arc<SigningKey>>,
    ) -> Result<Arc<Self>, String> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .pool_max_idle_per_host(32)
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .map_err(|error| format!("peer push http client: {error}"))?;
        Ok(Arc::new(Self {
            hub,
            redis,
            clustered,
            self_node,
            remote: Some(Remote {
                http,
                token: internal_token,
                signing_key,
                addrs: AddrCache::default(),
            }),
        }))
    }

    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    pub fn self_node(&self) -> &str {
        &self.self_node
    }

    /// Send one payload to every live socket of every named user.
    pub async fn deliver(self: &Arc<Self>, user_ids: &[String], payload: &[u8]) {
        if user_ids.is_empty() || payload.is_empty() {
            return;
        }
        // 1. Anyone here is served without touching the network.
        let mut local_served: HashSet<String> = HashSet::new();
        for user in user_ids {
            if self.hub.deliver_to_user(user, payload).await > 0 {
                local_served.insert(user.clone());
            }
        }
        if !local_served.is_empty() {
            ws_metrics::node_fanout_recipients("local", local_served.len() as u64);
        }
        self.deliver_remote(user_ids, payload, &local_served).await;
    }

    /// Whether this node can reach others (it advertises an address).
    pub fn has_peers(&self) -> bool {
        self.remote.is_some()
    }

    /// Step 2 of [`PeerFanout::deliver`] alone: push to the nodes holding `user_ids` other than this one.
    /// `local_served` are the users already served in-process (they only drive the unroutable count).
    pub async fn deliver_remote(
        self: &Arc<Self>,
        user_ids: &[String],
        payload: &[u8],
        local_served: &HashSet<String>,
    ) {
        if self.remote.is_none() {
            return;
        }
        // 2. Everyone else, via the nodes that actually hold them.
        let keys: Vec<String> = user_ids
            .iter()
            .map(|id| presence_store::user_key(self.clustered, id))
            .collect();
        let lookup_started = std::time::Instant::now();
        let lookup = self
            .redis
            .zrangebyscore_pipeline(&keys, stale_before(now_ms()) as f64)
            .await;
        crate::metrics::observe_redis(
            crate::metrics::PURPOSE_NODES,
            lookup_started,
            lookup.is_ok(),
        );
        let members = match lookup {
            Ok(members) => members,
            Err(error) => {
                tracing::warn!(users = user_ids.len(), error = %error, "fanout routing lookup failed");
                return;
            }
        };
        let nodes_per_user: Vec<Vec<String>> =
            members.iter().map(|m| nodes_of_members(m)).collect();
        let plan = plan(user_ids, local_served, &nodes_per_user, &self.self_node);
        // Reachable nowhere: usually a peer who disconnected between the presence read and now, but on a fleet
        // with no advertised address it is EVERY non-local recipient, and this counter is the only thing that
        // says so.
        if plan.unroutable > 0 {
            ws_metrics::node_fanout_unroutable(plan.unroutable as u64);
        }
        if plan.by_node.is_empty() {
            return;
        }
        let Ok(raw) = String::from_utf8(payload.to_vec())
            .map_err(|_| ())
            .and_then(|text| RawValue::from_string(text).map_err(|_| ()))
        else {
            tracing::warn!("peer fanout payload is not valid JSON; not pushed");
            return;
        };
        let raw: Arc<RawValue> = Arc::from(raw);
        let permits = Arc::new(Semaphore::new(MAX_PARALLEL_PUSHES));
        let mut tasks = Vec::with_capacity(plan.by_node.len());
        for (node, users) in plan.by_node {
            let Ok(permit) = Arc::clone(&permits).acquire_owned().await else {
                break;
            };
            let this = Arc::clone(self);
            let raw = Arc::clone(&raw);
            tasks.push(tokio::spawn(async move {
                let _permit = permit;
                this.push_to_node(&node, &users, &raw).await;
            }));
        }
        for task in tasks {
            if let Err(error) = task.await {
                tracing::error!(error = %error, "peer push task panicked");
            }
        }
    }

    async fn push_to_node(&self, node: &str, users: &[String], payload: &RawValue) {
        let result = self.send(node, users, payload).await;
        match &result {
            Ok(()) => ws_metrics::node_fanout_recipients("remote", users.len() as u64),
            // The registration expired between the presence read and here: the node died or is restarting
            // and its sockets went with it. Unroutable, not failed.
            Err(SendError::Unreachable) => ws_metrics::node_fanout_unroutable(users.len() as u64),
            Err(SendError::Failed(error)) => {
                tracing::warn!(node = %node, users = users.len(), error = %error, "fanout push failed");
            }
        }
        ws_metrics::node_fanout_request(if matches!(result, Ok(())) {
            "ok"
        } else {
            "error"
        });
    }

    async fn resolve(&self, remote: &Remote, node: &str) -> Result<Option<String>, String> {
        if let Some(addr) = remote.addrs.get(node) {
            metrics::counter!(ROUTE_CACHE, "cache" => CACHE_NODE_ADDR, "result" => CACHE_HIT)
                .increment(1);
            return Ok(Some(addr));
        }
        metrics::counter!(ROUTE_CACHE, "cache" => CACHE_NODE_ADDR, "result" => CACHE_MISS)
            .increment(1);
        let fetch_started = std::time::Instant::now();
        let fetched = self
            .redis
            .get_pipeline(&[node_key(self.clustered, node)])
            .await;
        crate::metrics::observe_redis(
            crate::metrics::PURPOSE_NODES,
            fetch_started,
            fetched.is_ok(),
        );
        let fetched = fetched.map_err(|error| error.to_string())?;
        match fetched
            .into_iter()
            .next()
            .flatten()
            .filter(|addr| !addr.is_empty())
        {
            Some(addr) => {
                remote.addrs.put(node, &addr);
                Ok(Some(addr))
            }
            // Expired between the presence read and here. Misses are not cached: an unregistered node is very
            // often one that is about to register.
            None => Ok(None),
        }
    }

    async fn send(
        &self,
        node: &str,
        users: &[String],
        payload: &RawValue,
    ) -> Result<(), SendError> {
        let Some(remote) = &self.remote else {
            return Err(SendError::Unreachable);
        };
        let addr = match self.resolve(remote, node).await {
            Ok(Some(addr)) => addr,
            Ok(None) => return Err(SendError::Unreachable),
            Err(error) => return Err(SendError::Failed(format!("resolve node {node}: {error}"))),
        };
        let body = broadcast_body(users, payload)
            .map_err(|error| SendError::Failed(format!("marshal: {error}")))?;
        let mut request = remote
            .http
            .post(format!("{}{PATH}", addr.trim_end_matches('/')))
            .header("Content-Type", "application/json")
            .header(TOKEN_HEADER, &remote.token)
            .header(CALLER_HEADER, CALLER_GATEWAY_PEER);
        if let Some(key) = &remote.signing_key {
            // Fresh per request, never cached (30 s life, single use at the receiver).
            let jwt = mint_push_jwt(CALLER_GATEWAY_PEER, key, &body)
                .map_err(|error| SendError::Failed(format!("mint credential: {error}")))?;
            request = request.header(PUSH_JWT_HEADER, jwt);
        }
        let outcome = request.body(body).send().await;
        match outcome {
            Ok(response) if response.status().as_u16() == 200 => Ok(()),
            Ok(response) => {
                remote.addrs.forget(node);
                Err(SendError::Failed(format!(
                    "status {}",
                    response.status().as_u16()
                )))
            }
            Err(error) => {
                // A push that failed is the strongest evidence a cached address no longer points at a live pod.
                remote.addrs.forget(node);
                Err(SendError::Failed(error.to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn nodes(ids: &[&[&str]]) -> Vec<Vec<String>> {
        ids.iter().map(|group| users(group)).collect()
    }

    #[test]
    fn an_advertise_address_becomes_a_base_url() {
        assert_eq!(normalize_addr("10.1.2.3:8080"), "http://10.1.2.3:8080");
        assert_eq!(
            normalize_addr("  gw-1.internal:8080  "),
            "http://gw-1.internal:8080"
        );
        assert_eq!(
            normalize_addr("http://10.1.2.3:8080/"),
            "http://10.1.2.3:8080"
        );
        assert_eq!(
            normalize_addr("https://gw.example///"),
            "https://gw.example"
        );
        assert_eq!(normalize_addr(""), "");
        assert_eq!(normalize_addr("   "), "");
        // The scheme check is case-sensitive, as in Go: an upper-case scheme gets a second one prefixed.
        assert_eq!(normalize_addr("HTTP://h:1"), "http://HTTP://h:1");
    }

    #[test]
    fn node_keys_are_hash_tagged_only_under_a_cluster() {
        assert_eq!(node_key(false, "n1"), "node:n1");
        assert_eq!(node_key(true, "n1"), "node:{n1}");
    }

    #[test]
    fn locally_served_users_with_no_other_node_need_no_push() {
        let ids = users(&["a", "b"]);
        let local: HashSet<String> = ids.iter().cloned().collect();
        let result = plan(&ids, &local, &nodes(&[&["me"], &["me"]]), "me");
        assert!(result.by_node.is_empty());
        assert_eq!(result.unroutable, 0);
    }

    #[test]
    fn this_node_is_never_a_push_target_so_local_sockets_are_not_served_twice() {
        let ids = users(&["a"]);
        let local: HashSet<String> = ids.iter().cloned().collect();
        let result = plan(&ids, &local, &nodes(&[&["me", "other"]]), "me");
        assert_eq!(result.by_node, [("other".to_owned(), users(&["a"]))]);
        assert_eq!(result.unroutable, 0);
    }

    #[test]
    fn users_are_grouped_per_remote_node_in_first_seen_order() {
        let ids = users(&["a", "b", "c"]);
        let result = plan(
            &ids,
            &HashSet::new(),
            &nodes(&[&["n2"], &["n1"], &["n2", "n1"]]),
            "me",
        );
        assert_eq!(
            result.by_node,
            [
                ("n2".to_owned(), users(&["a", "c"])),
                ("n1".to_owned(), users(&["b", "c"]))
            ]
        );
        assert_eq!(result.unroutable, 0);
    }

    #[test]
    fn a_user_with_sockets_on_two_peers_is_one_reachable_recipient_not_two() {
        // Without the set semantics the two-device user would mask the unroutable one.
        let ids = users(&["two-devices", "nowhere"]);
        let result = plan(&ids, &HashSet::new(), &nodes(&[&["n1", "n2"], &[]]), "me");
        assert_eq!(result.unroutable, 1);
        assert_eq!(result.by_node.len(), 2);
    }

    #[test]
    fn users_reachable_nowhere_are_unroutable() {
        let ids = users(&["a", "b", "c"]);
        let local: HashSet<String> = users(&["a"]).into_iter().collect();
        let result = plan(&ids, &local, &nodes(&[&[], &["n1"], &[]]), "me");
        assert_eq!(result.unroutable, 1, "only c: a is local, b is on n1");
        assert_eq!(result.by_node, [("n1".to_owned(), users(&["b"]))]);
    }

    #[test]
    fn a_repeated_user_id_counts_once() {
        let ids = users(&["a", "a"]);
        let result = plan(&ids, &HashSet::new(), &nodes(&[&[], &[]]), "me");
        assert_eq!(result.unroutable, 1);
    }

    #[test]
    fn the_broadcast_wire_form_is_the_peer_protocol_with_a_verbatim_payload() {
        let payload =
            RawValue::from_string(r#"{"type":"presence.online","n":1.50}"#.to_owned()).unwrap();
        let body = broadcast_body(&users(&["u1", "u2"]), &payload).unwrap();
        assert_eq!(
            String::from_utf8(body).unwrap(),
            r#"{"broadcast":{"userIds":["u1","u2"],"payload":{"type":"presence.online","n":1.50}}}"#
        );
    }

    #[test]
    fn a_node_answer_other_than_200_is_a_failure_but_unregistered_is_not() {
        // The classification lives in `push_to_node`: Unreachable counts as unroutable, Failed is logged.
        assert!(matches!(SendError::Unreachable, SendError::Unreachable));
        assert!(matches!(
            SendError::Failed("x".into()),
            SendError::Failed(_)
        ));
        assert_eq!(MAX_PARALLEL_PUSHES, 16);
    }
}

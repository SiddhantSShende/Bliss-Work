// Package metrics holds the gateway's domain telemetry.
//
// ── Why this is a package and not more of server/metrics.go ──────────────────
// The HTTP request counters live in internal/server because they belong to the
// HTTP middleware and nothing else needs them. These do not: connection counts
// are owned by the hub, fan-out counts by the Kafka consumer, and Redis counts
// by the store. server already imports all three, so putting these there would
// be an import cycle. A leaf package that everyone can import is the shape that
// works.
//
// ── What these are actually for ──────────────────────────────────────────────
// The gateway had exactly two metrics — request count and request duration —
// which say nothing about the thing that governs whether it scales. Every pod
// subscribes to Kafka under its own consumer group, so every pod receives every
// event on every fan-out topic and discards what is not addressed to one of its
// sockets. That waste is the binding constraint on the whole real-time tier and
// it was, until these, entirely unobservable in production.
//
// FanoutRecipients / FanoutDiscarded is the number that matters. It is the
// proportion of work this pod did on behalf of users it has never heard of,
// and it should fall to roughly zero once delivery is routed rather than
// broadcast. Everything else here is either a capacity signal or a check on an
// assumption made while sizing one.
package metrics

import (
	"context"
	"errors"
	"net"
	"sync/atomic"
	"time"

	"github.com/prometheus/client_golang/prometheus"
)

// ── Connections ──────────────────────────────────────────────────────────────

// NOTE: there is deliberately no gauge for the live connection count here.
// `ws_connections` already exists, registered in internal/server/server.go as a
// prometheus.GaugeFunc that reads hub.Count() at SCRAPE time. That is the
// better shape — a counter incremented on Add and decremented on Remove can
// drift if a teardown path is ever missed, and a func gauge cannot — so this
// package does not compete with it. It is also the metric to autoscale on:
// a websocket costs memory and two goroutines for as long as it is open and
// almost no CPU while idle, so CPU utilisation is close to uncorrelated with
// how full a pod actually is.

var (
	// ConnectionsRejectedTotal counts upgrades refused at a cap.
	//
	// The `reason` label is the point. "node" means this pod is full and the
	// fleet needs more capacity; "per_user" means one client is opening sockets
	// in a loop and capacity is fine. Those call for opposite responses, and an
	// unlabelled counter would make them indistinguishable.
	ConnectionsRejectedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_connections_rejected_total",
		Help: "Websocket upgrades refused, by which cap was hit.",
	}, []string{"reason"})

	// ConnectionsShedTotal counts sockets dropped for being too slow to drain.
	//
	// Not an error: the event is already in the user's replay outbox and comes
	// back on reconnect. It IS the signal that sendChanCap is too small for
	// real traffic, so it is the number to watch after changing it.
	ConnectionsShedTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_connections_shed_total",
		Help: "Sockets closed because their outbound buffer was full.",
	})

	// SendBufferDepth is how full outbound buffers actually get.
	//
	// This exists to check an assumption rather than to alarm on. sendChanCap
	// was cut from 512 to 64 on the argument that a socket holding more than a
	// short burst is behind rather than bursty, and that shedding it is both
	// cheap and lossless. This is the distribution that either supports that or
	// refutes it — if the p99 sits near the cap, the argument was wrong.
	//
	// Observed on every enqueue, which is the only way to get a real
	// distribution. A histogram observation is a few atomic adds; at the
	// volumes where that cost matters, the fan-out itself dominates it.
	SendBufferDepth = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name: "ws_send_buffer_depth",
		Help: "Queued messages on a connection's outbound buffer at enqueue time.",
		// Tuned to sendChanCap=64, with headroom above it so a raised cap still
		// produces a readable distribution rather than one saturated bucket.
		Buckets: []float64{0, 1, 2, 4, 8, 16, 32, 48, 64, 128, 256, 512},
	})
)

// ── Fan-out ──────────────────────────────────────────────────────────────────

var (
	// FanoutEventsConsumed counts events read from Kafka by this pod.
	//
	// Identical on every pod today, because each one subscribes under its own
	// consumer group and therefore receives the entire stream. That it is
	// identical is itself the finding.
	FanoutEventsConsumed = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_events_consumed_total",
		Help: "Events read from Kafka by this node.",
	})

	// FanoutRecipientsTotal counts (event, recipient) pairs this pod processed.
	// One event addressed to forty people is forty here.
	FanoutRecipientsTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_recipients_total",
		Help: "Event-recipient pairs processed by this node.",
	})

	// FanoutDeliveredTotal counts pairs where the recipient had a socket HERE.
	FanoutDeliveredTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_delivered_total",
		Help: "Event-recipient pairs delivered to a socket on this node.",
	})

	// FanoutDiscardedTotal counts pairs whose recipient is not on this node.
	//
	// THE AMPLIFICATION NUMBER. Divide by FanoutRecipientsTotal and you have
	// the share of this pod's fan-out work done for users it does not serve.
	// With N pods and users spread evenly it tends to (N-1)/N — so it gets
	// WORSE as the fleet grows, which is the opposite of what adding capacity
	// is supposed to do, and is why routed delivery is the next piece of work.
	FanoutDiscardedTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_discarded_total",
		Help: "Event-recipient pairs computed on this node for users it does not hold.",
	})

	// ReplayTruncatedTotal counts reconnect replays where the client's cursor
	// was further behind than maxReplayHard entries, so the batch sent back
	// was NOT the full backlog since that cursor — see store.Replay. Each
	// occurrence is paired with a `replay.done{truncated:true}` frame sent to
	// that same client (internal/server/conn.go onHello), so this counter is
	// the server-side half of "did we tell the client recovery was
	// incomplete," distinct from a routine, fully-served replay.
	ReplayTruncatedTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_replay_truncated_total",
		Help: "Reconnect replays where the cursor-to-now backlog exceeded maxReplayHard and the client was told so.",
	})

	// FanoutOutboxWritesTotal counts replay-outbox writes attempted.
	//
	// Tracks FanoutRecipientsTotal, because the outbox is written for every
	// recipient on every pod — so the same Redis write happens once per pod.
	// The `result` label separates a Redis problem from a fan-out problem.
	FanoutOutboxWritesTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_fanout_outbox_writes_total",
		Help: "Replay-outbox writes attempted during fan-out, by outcome.",
	}, []string{"result"})

	// FanoutEventsSkippedTotal counts events consumed and deliberately NOT
	// delivered because no retry could ever make them deliverable (today:
	// payloads that do not parse). The offset moves past these, so this counter
	// is the only trace they leave — a non-zero rate is a producer bug.
	FanoutEventsSkippedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_fanout_events_skipped_total",
		Help: "Events consumed but skipped as permanently undeliverable, by reason.",
	}, []string{"reason"})

	// RouteRetriesTotal counts routed-delivery attempts that failed on a
	// transient dependency error (Redis) and were retried without committing
	// the Kafka offset. A sustained rate means the consumer is stalled behind a
	// Redis problem — which is the correct behaviour, and worth an alert.
	RouteRetriesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_route_retries_total",
		Help: "Routed-delivery attempts retried after a transient dependency failure.",
	})

	// FanoutRetriesTotal counts broadcast-mode fan-out attempts that failed to
	// durably write a recipient's replay outbox after exhausting
	// outboxWriteMaxAttempts, and were retried without committing the Kafka
	// offset. Mirrors RouteRetriesTotal for the sibling (routed) path; a
	// sustained rate means this node is stalled behind a Redis problem, which
	// is the correct behaviour and worth an alert.
	FanoutRetriesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_retries_total",
		Help: "Broadcast-mode fan-out attempts retried after a durable outbox-write failure.",
	})
)

// SkipUnparseable is the FanoutEventsSkippedTotal reason for a payload that is
// not valid JSON.
const SkipUnparseable = "unparseable"

// ── Routed delivery ──────────────────────────────────────────────────────────
//
// The replacement for broadcast fan-out. These are what say whether it is
// actually carrying traffic, which is the question that governs when the old
// path can be switched off — running both at once is safe (delivery is
// idempotent and clients dedupe on eventId) but only worth doing briefly.

var (
	// PushSentTotal counts deliveries the delivery service handed to a node.
	PushSentTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_push_sent_total",
		Help: "Deliveries pushed to a gateway node, by outcome.",
	}, []string{"result"})

	// PushRequestsTotal counts push REQUESTS, one per node per batch, as
	// distinct from the deliveries inside them. The ratio between the two is
	// the batching factor — the thing that decides whether an HTTP-per-batch
	// transport is adequate or whether this needs a persistent stream.
	PushRequestsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_push_requests_total",
		Help: "Push requests made to gateway nodes, by outcome.",
	}, []string{"result"})

	// PushUnroutableTotal counts recipients with no live node to send to.
	//
	// Not an error — an offline user is the ordinary case, and their events are
	// in the replay outbox waiting for them. It is the routed-mode counterpart
	// of FanoutDiscardedTotal, and the contrast is the point: broadcast
	// DISCARDS work it already did, routed mode never does the work at all.
	PushUnroutableTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_push_unroutable_total",
		Help: "Recipients with no live gateway node; left for replay on reconnect.",
	})

	// PushReceivedTotal counts requests and deliveries arriving at a gateway
	// node's internal push endpoint, by outcome. Besides delivered/missing it
	// records WHY a request was refused: unauthorized (bad shared token or
	// signed credential), legacy_rejected (unsigned while legacy auth is off),
	// downgrade_rejected (unsigned for a role that has a key), replayed,
	// replay_guard_full, forbidden (wrong batch shape for the role),
	// forbidden_type (event type outside the role's vocabulary) and too_large.
	//
	// `missing` means the recipient had already disconnected by the time the
	// push landed. A steady stream of it means the routing table is lagging
	// reality rather than that clients are flaky.
	PushReceivedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_push_received_total",
		Help: "Deliveries received by this node from the delivery service.",
	}, []string{"result"})

	// PushShedTotal counts deliveries NOT sent because the target node's push queue
	// was full (a slow or unreachable gateway). They are already in the recipients'
	// replay outboxes, so this costs those users a reconnect, never a message.
	PushShedTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_push_shed_total",
		Help: "Deliveries dropped from a gateway node's push queue because it was full; recovered from replay.",
	})

	// PushNodeExpiredTotal counts deliveries dropped because the node that was
	// supposed to receive them had no address in the registry by push time —
	// NOT because an HTTP push was attempted and failed.
	//
	// Before this existed, that case was folded into
	// PushRequestsTotal/PushSentTotal{result="error"} alongside a push that
	// really was sent and really did fail (bad status, timeout, connection
	// refused). Both looked identical on a dashboard, but they mean different
	// things: this one means "the registry already knew this node was gone, so
	// delivery-svc never dialed it," which is the ORDINARY case for a pod that
	// crashed or rolled between the presence read and the push — one line in
	// `pushAll`, no network call, nothing to retry. A real push failure means a
	// registered, apparently-live node did not answer, which is the case worth
	// paging on if it persists. Splitting them is what lets an alert on
	// sustained push failure actually mean "a live-looking node is unreachable"
	// instead of firing every time a pod recycles.
	PushNodeExpiredTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_push_node_expired_total",
		Help: "Deliveries dropped because the target node had no registered address; no push was attempted.",
	})
)

// ── Cross-node RTC and presence ──────────────────────────────────────────────
//
// Separate from the ws_push_* family above even though they share a transport,
// because they answer a different question and are emitted by a different
// process. ws_push_* is delivery-svc pushing fan-out events INTO gateways, and
// its rate climbing is the signal that routed mode is working. These are one
// gateway reaching ANOTHER gateway to place a signalling frame or a presence
// transition, and they exist in both fan-out modes. Folding them together would
// make ws_push_sent_total climb on a fleet that has no delivery-svc at all.

var (
	// NodeFanoutRequestsTotal counts peer-node requests, one per node per event.
	NodeFanoutRequestsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_node_fanout_requests_total",
		Help: "Requests made to peer gateway nodes for RTC signalling and presence.",
	}, []string{"result"})

	// NodeFanoutRecipientsTotal counts recipients, split by where they were
	// reached. `local` never touched the network; `remote` crossed to a peer.
	//
	// The ratio is worth watching for its own sake: a high local share means the
	// load balancer's userId affinity is doing its job and calls are landing
	// both parties on one pod, which is the cheapest possible outcome.
	NodeFanoutRecipientsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_node_fanout_recipients_total",
		Help: "Recipients of a cross-node RTC or presence delivery, by where they were reached.",
	}, []string{"where"})

	// NodeFanoutUnroutableTotal counts recipients found neither here nor on any
	// registered node.
	//
	// This is the metric that catches the one silent misconfiguration in this
	// design. A fleet where WS_ADVERTISE_ADDR is unset registers no nodes, so
	// every recipient who is not local is unroutable — calls between users on
	// different pods simply never connect, and nothing else in the system looks
	// wrong. Some of this is ordinary (a peer who closed their laptop between
	// the presence read and the send), so it is the RATE relative to `remote`
	// that matters, which is what the alert in rules/gateway.yml keys on.
	NodeFanoutUnroutableTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_node_fanout_unroutable_total",
		Help: "Recipients with no local socket and no registered node to reach them on.",
	})
)

// Where a cross-node recipient was reached.
const (
	WhereLocal  = "local"
	WhereRemote = "remote"
)

// RouteCacheTotal counts lookups served from a local cache rather than Redis.
//
// Every rtc.* frame asks the same two questions — is this peer a same-org online
// user, and what address reaches their node — and ICE candidates trickle, so a
// single call setup asks them dozens of times over a few seconds. The hit ratio
// is what says whether the caches are doing their job; if it collapses, the
// Redis load they were introduced to remove has come back.
var RouteCacheTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
	Name: "ws_route_cache_total",
	Help: "Signalling route lookups, by cache and whether they were served locally.",
}, []string{"cache", "result"})

// Route caches and their outcomes.
const (
	// CachePeer is the same-org online check for a signalling destination.
	CachePeer = "peer"
	// CacheNodeAddr is the node id → address mapping.
	CacheNodeAddr = "node_addr"
	// CacheBlock is Forward's block-list check (signal/dispatcher.go's
	// forwardAllowed) — unlike CachePeer/CacheNodeAddr this one caches BOTH
	// hit outcomes (blocked and not-blocked), see that cache's own comment.
	CacheBlock = "block"

	CacheHit  = "hit"
	CacheMiss = "miss"
)

// ── Redis ────────────────────────────────────────────────────────────────────

var (
	// RedisOpsTotal counts Redis round trips by what they were for.
	//
	// The `purpose` split is what makes this actionable. One Redis serves
	// presence heartbeats, replay outboxes and pub/sub, and those have very
	// different shapes — presence is a high-rate write of tiny values, replay
	// is a lower-rate write to large sorted sets. Sizing or sharding the tier
	// needs to know which of them is the load, and an aggregate cannot say.
	RedisOpsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_redis_ops_total",
		Help: "Redis operations by purpose and outcome.",
	}, []string{"purpose", "result"})

	// RedisOpDuration is latency by purpose, for the same reason.
	RedisOpDuration = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "ws_redis_op_duration_seconds",
		Help:    "Redis operation latency by purpose.",
		Buckets: []float64{.0005, .001, .0025, .005, .01, .025, .05, .1, .25, .5, 1},
	}, []string{"purpose"})
)

// Redis purposes. Constants rather than string literals at the call sites, so a
// typo becomes a compile error instead of a silently separate time series.
const (
	// PurposePresence covers the heartbeat and online-set traffic. Highest
	// rate by a wide margin: every socket writes every ping interval.
	PurposePresence = "presence"
	// PurposeOutbox covers the per-user replay buffers.
	PurposeOutbox = "outbox"
	// PurposeNodes covers the node registry — which node holds a user, and what
	// address reaches it.
	//
	// This replaces a `pubsub` purpose that no longer has any call sites: RTC
	// signalling and presence stopped using Redis pub/sub, and pre-creating a
	// series for traffic that can no longer occur would leave a dashboard panel
	// reading a permanent, meaningless zero. The registry took over that role
	// and is a genuinely separate load shape from the presence heartbeats it was
	// previously counted with — small reads on the signalling path, rather than
	// a high-rate write from every socket on a timer.
	PurposeNodes = "nodes"
)

// ── Session revocation ───────────────────────────────────────────────────────
//
// See internal/revoke. These exist to answer one question in production: is a
// revoke (self-service "sign out" or an admin kicking a member) actually
// reaching connected sockets promptly, or is enforcement silently falling
// back to the slower token-expiry check in server/conn.go's writeLoop?

var (
	// SessionRevokeEventsTotal counts session.revoked events this node
	// processed — identical on every node, since each subscribes to the
	// entire auth.events stream (see revoke.New's doc comment on why that is
	// the right shape here, unlike fan-out).
	SessionRevokeEventsTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_session_revoke_events_total",
		Help: "session.revoked events read from auth.events by this node.",
	})

	// SessionRevokeDisconnectsTotal counts sockets actually closed as a
	// result. Near-zero relative to SessionRevokeEventsTotal is the ordinary
	// case (most revokes target a session with no currently-open socket, or
	// one that lives on a different node); a sustained zero on EVERY node for
	// a workload that should be producing some is the sign this pipeline
	// stopped working.
	SessionRevokeDisconnectsTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_session_revoke_disconnects_total",
		Help: "Sockets force-closed because their session was revoked.",
	})
)

// ── TURN ─────────────────────────────────────────────────────────────────────

// TurnCredentialsTotal counts credential mints, and whether a relay was
// actually on offer.
//
// The `turn` label is the interesting half. When no TURN secret or URL is
// configured the endpoint still answers 200 — with STUN only — and every client
// behind a symmetric NAT then fails to connect while the API looks healthy.
// That is not hypothetical: the Helm chart ships no coturn at all, so a
// Kubernetes deployment is in exactly this state. `turn="unavailable"` climbing
// is the signal, and there was previously nothing that showed it.
var TurnCredentialsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
	Name: "ws_turn_credentials_total",
	Help: "ICE credential responses issued, by whether a TURN relay was offered.",
}, []string{"turn"})

// TURN availability label values.
const (
	TurnOffered     = "offered"
	TurnUnavailable = "unavailable"
)

// ── Token renewal ────────────────────────────────────────────────────────────

var (
	// TokenRenewRequestsTotal counts server-initiated `token.refresh.required`
	// nudges. The access token is short-lived (300 s in production) and the
	// socket is closed at its expiry, so the gateway asks the client to renew
	// shortly before. Roughly one per live socket per token lifetime is the
	// healthy rate.
	TokenRenewRequestsTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_token_renew_requests_total",
		Help: "Renewal requests (token.refresh.required) sent to clients ahead of token expiry.",
	})

	// TokenRenewalsTotal counts auth.renew outcomes. `result` is "success" or a
	// failure reason: "invalid" (token did not verify), "identity_mismatch"
	// (a different user), "session_mismatch" (a different refresh-token family).
	TokenRenewalsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_token_renewals_total",
		Help: "auth.renew frames handled, by outcome.",
	}, []string{"result"})

	// TokenExpiryClosesTotal counts sockets closed because their token expired
	// without being renewed. Before renewal was server-initiated this was ~89% of
	// all disconnects; it should now be near zero, and a sustained non-zero rate
	// means clients are not answering the renewal request.
	TokenExpiryClosesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_token_expiry_closes_total",
		Help: "Sockets closed by the gateway because the access token expired un-renewed.",
	})

	// AuthzClosesTotal counts sockets closed because the holder's authorization
	// changed (stale_authorization) or could not be vouched for with Redis down
	// (authorization_unavailable) — see internal/auth.CheckAuthz.
	AuthzClosesTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_authz_closes_total",
		Help: "Sockets closed by the gateway because of a stale or unverifiable authorization version.",
	}, []string{"reason"})

	// AuthzAnnouncementClosesTotal counts sockets closed at once by an
	// authz:changed announcement (the fast path), as opposed to the ping-tick backstop.
	AuthzAnnouncementClosesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_authz_announcement_closes_total",
		Help: "Sockets closed immediately by an authz:changed announcement.",
	})
)

// ── Delivery latency, stage errors and persistence backlog ───────────────────
//
// What the gateway adds to "why was this message late" and "what is failing".
// Labels are bounded by code (five fan-out topics, a handful of named stages) —
// never a user, message or event id, which belong in logs.

var (
	// FanoutEventAgeSeconds is now − the Kafka record's timestamp when the
	// consumer picks it up: how far behind the log this node is, in time rather
	// than in offsets. An offset count cannot tell a busy topic from a stalled
	// consumer; the age of what is being consumed can.
	FanoutEventAgeSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "ws_fanout_event_age_seconds",
		Help:    "Age (now − Kafka timestamp) of a fan-out event when this node began processing it.",
		Buckets: []float64{0.01, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 15, 60, 300, 1800},
	}, []string{"topic"})

	// FanoutDeliveryLatencySeconds is now − the event's occurredAt when it has been
	// handed to the sockets on this node: the server-side latency from the
	// producer stamping the event (outbox, Kafka, consumer, hub) to the push
	// leaving for a socket. It excludes the network and the client.
	FanoutDeliveryLatencySeconds = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name:    "ws_fanout_delivery_latency_seconds",
		Help:    "Time from an event's occurredAt to this node pushing it to local sockets.",
		Buckets: []float64{0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 15, 60, 300},
	})

	// FanoutPersistDeferredTotal counts events whose replay-outbox write was not
	// completed inline and was handed to the background persister, so live delivery
	// of later events could continue. Each is still uncommitted in Kafka until it
	// is durable. A sustained rate means Redis is slow or down.
	FanoutPersistDeferredTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_persist_deferred_total",
		Help: "Events whose replay-outbox write was deferred to the background persister.",
	})

	// FanoutParkedRecipientsTotal counts recipients whose replay-outbox write was
	// given up on and parked on the Kafka parked topic so the offset could move.
	// Every increment is data that is NOT in Redis and is recoverable only by a
	// redrive (cmd/outbox-redrive), so any rate here is an operator task.
	// reason is rejected (Redis refused the write for that key) or timeout (kept
	// failing past WS_FANOUT_PARK_AFTER_S while Redis served other writes).
	FanoutParkedRecipientsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_fanout_parked_recipients_total",
		Help: "Recipients whose replay-outbox write was parked on the Kafka parked topic, by reason (rejected|timeout).",
	}, []string{"reason"})

	// FanoutParkFailuresTotal counts attempts to park that failed (topic missing,
	// broker down, record too large). The write stays owed and the offset held, so
	// this is the signal that the escape hatch itself is not working.
	FanoutParkFailuresTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_fanout_park_failures_total",
		Help: "Attempts to park an owed replay-outbox write that failed; the write stays owed.",
	})

	// TokenRenewLeadSeconds is the effective lead before expiry at which the
	// gateway asks clients to renew; 0 means renewal is deliberately off
	// (WS_TOKEN_RENEW_LEAD_SECONDS=0) and every socket closes at expiry by design.
	// Lets alerts on expiry closes tell "clients ignore the request" from "nobody
	// was asked".
	TokenRenewLeadSeconds = prometheus.NewGauge(prometheus.GaugeOpts{
		Name: "ws_token_renew_lead_seconds",
		Help: "Effective renewal lead in seconds; 0 when renewal requests are disabled.",
	})

	// ParkingEnabled says whether this process can park an owed replay-outbox write:
	// 1 yes, 0 no (WS_FANOUT_PARK_TOPIC is empty, so a write that can never succeed
	// holds its partition's offset indefinitely again), -1 not applicable (a process
	// that does not consume the fan-out topics). Alerted on == 0.
	ParkingEnabled = prometheus.NewGauge(prometheus.GaugeOpts{
		Name: "ws_fanout_parking_enabled",
		Help: "1 if this consumer can park an unwritable replay-outbox write, 0 if parking is disabled, -1 if not a fan-out consumer.",
	})

	// PushRetriesTotal counts re-sends of a push batch to a gateway node after a
	// failure a repeat could cure. A rising rate with ws_push_sent_total{result="ok"}
	// still healthy is a node that is flaky; with ws_push_shed_total rising it is a
	// node that is down or too slow to keep up.
	PushRetriesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_push_retries_total",
		Help: "Push batches re-sent to a gateway node after a retryable failure.",
	})

	// RouteAbandonedTotal counts events whose live push was abandoned because the
	// routing lookup kept failing for longer than the give-up window. The event IS
	// in every recipient's replay outbox (it is written first); recipients who are
	// connected will not see it until they reconnect or resync.
	RouteAbandonedTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_route_abandoned_total",
		Help: "Events whose live push was abandoned after the routing lookup kept failing; the replay outbox holds them.",
	})

	// ReplayOutcomesTotal counts how each hello's catch-up ended. ok is a complete
	// replay.done; unavailable is a dependency failure (Redis read or message
	// hydration) — the client was sent replay.failed, or closed to retry if it
	// predates that frame; auth, bad_request and too_soon are refusals about the
	// hello itself; cancelled is a socket that went away mid-hello. The split
	// between ok and unavailable is the replay SLO; before this, a failed replay
	// was indistinguishable from a successful one in every metric.
	ReplayOutcomesTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_replay_outcomes_total",
		Help: "How hello catch-up ended, by outcome (ok|unavailable|auth|bad_request|too_soon|cancelled).",
	}, []string{"outcome"})

	// AckPostDurationSeconds is how long one delivery-ack POST to messaging-svc
	// took (a single attempt, success or not).
	AckPostDurationSeconds = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name:    "ws_ack_post_duration_seconds",
		Help:    "Duration of one delivery-ack POST attempt to messaging-svc.",
		Buckets: []float64{0.005, 0.025, 0.1, 0.25, 0.5, 1, 2.5, 5},
	})

	// FramesRejectedTotal counts client frames the gateway refused to act on, by
	// why. None of these is a normal event for a conforming client: malformed and
	// oversize frames are bugs or probing; rate_limited and duplicate mean a
	// client is sending faster or more often than any shipped client does;
	// queue_full means a dependency is slow enough that frames are being shed;
	// user_hello_budget means one user is cycling connections to repeat the
	// expensive hello.
	FramesRejectedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_frames_rejected_total",
		Help: "Client frames refused, by reason (binary|malformed|oversize|rate_limited|duplicate|queue_full|user_hello_budget).",
	}, []string{"reason"})

	// FrameAbuseClosesTotal counts connections closed because a client kept
	// sending frames that were refused faster than its violation budget refills.
	FrameAbuseClosesTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "ws_frame_abuse_closes_total",
		Help: "Connections closed for sustained malformed, oversize or excessive traffic.",
	})

	// HelloDurationSeconds is how long a hello took to finish (ready, presence
	// snapshot, replay, hydrate, replay.done) — the time a reconnecting client
	// spends catching up, and the first thing to grow when a dependency is slow.
	HelloDurationSeconds = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name:    "ws_hello_duration_seconds",
		Help:    "Duration of hello handling (catch-up burst) for a connection.",
		Buckets: []float64{0.01, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10, 30},
	})

	// StageErrorsTotal counts failed attempts at a pipeline stage; kind separates
	// a timeout from any other error, because they call for different responses
	// (a slow dependency versus a broken one). Stages: fanout_fetch, fanout_persist,
	// fanout_commit, ack_post, hydrate.
	StageErrorsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_stage_errors_total",
		Help: "Failed attempts at a delivery pipeline stage, by stage and kind (timeout|error).",
	}, []string{"stage", "kind"})

	// StageTerminalTotal counts work a stage gave up on for good — nothing will
	// retry it. Every increment is a delivery that did not happen (today: a
	// dropped delivery-ack batch, a failed replay hydrate).
	StageTerminalTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_stage_terminal_failures_total",
		Help: "Work abandoned by a delivery pipeline stage after exhausting its retries.",
	}, []string{"stage"})
)

// Pipeline stage names for StageErrorsTotal / StageTerminalTotal.
const (
	StageFanoutFetch   = "fanout_fetch"
	StageFanoutPersist = "fanout_persist"
	StageFanoutCommit  = "fanout_commit"
	StageAckPost       = "ack_post"
	StageHydrate       = "hydrate"
	// StageHello is the dependency work of a hello (presence snapshot, replay
	// read); StageFrame is any other frame handler that outlived its deadline.
	StageHello = "hello"
	StageFrame = "frame_handler"
	// StagePush is a routed-delivery push to a gateway node.
	StagePush = "push"
)

// StageError records one failed attempt at stage, classifying a deadline or
// network timeout separately from other errors.
func StageError(stage string, err error) {
	if err == nil {
		return
	}
	kind := "error"
	var ne net.Error
	if errors.Is(err, context.DeadlineExceeded) || (errors.As(err, &ne) && ne.Timeout()) {
		kind = "timeout"
	}
	StageErrorsTotal.WithLabelValues(stage, kind).Inc()
}

// commitProbe reports the commit watermark's state at scrape time.
var commitProbe atomic.Pointer[func() (outstanding int, paused bool)]

// SetFanoutCommitProbe installs the function the commit gauges read.
func SetFanoutCommitProbe(f func() (outstanding int, paused bool)) { commitProbe.Store(&f) }

func commitState() (int, bool) {
	if f := commitProbe.Load(); f != nil {
		return (*f)()
	}
	return 0, false
}

var (
	fanoutCommitOutstanding = prometheus.NewGaugeFunc(prometheus.GaugeOpts{
		Name: "ws_fanout_commit_outstanding_records",
		Help: "Records fetched from Kafka but not yet committable (unfinished, or finished behind an unfinished earlier record).",
	}, func() float64 { n, _ := commitState(); return float64(n) })

	fanoutConsumerPaused = prometheus.NewGaugeFunc(prometheus.GaugeOpts{
		Name: "ws_fanout_consumer_paused",
		Help: "1 while the consumer has stopped fetching because too many records are uncommittable (back-pressure); 0 otherwise. Distinguishes a deliberate pause from an idle or dead consumer.",
	}, func() float64 {
		if _, p := commitState(); p {
			return 1
		}
		return 0
	})
)

// routeStuckProbe reports how long the routed consumer has been retrying its
// current record (0 when it is not).
var routeStuckProbe atomic.Pointer[func() time.Duration]

// SetRouteStuckProbe installs the function the gauge below reads.
func SetRouteStuckProbe(f func() time.Duration) { routeStuckProbe.Store(&f) }

var routeStuck = prometheus.NewGaugeFunc(prometheus.GaugeOpts{
	Name: "ws_route_stuck_seconds",
	Help: "How long delivery-svc has been retrying one record without finishing it (0 when it is not blocked). The routed consumer is serial, so while this is non-zero nothing behind that record moves.",
}, RouteStuckSeconds)

// RouteStuckSeconds is the value the gauge above reports.
func RouteStuckSeconds() float64 {
	if f := routeStuckProbe.Load(); f != nil {
		return (*f)().Seconds()
	}
	return 0
}

// persistProbe reports the background persister's backlog at scrape time. It is
// read through a GaugeFunc rather than kept as a Set() gauge so an idle or
// stuck persister cannot leave a stale number behind: the oldest-age gauge must
// keep climbing while nothing is happening.
var persistProbe atomic.Pointer[func() (pending int, oldest time.Duration)]

// SetFanoutPersistProbe installs the function the backlog gauges read.
func SetFanoutPersistProbe(f func() (pending int, oldest time.Duration)) { persistProbe.Store(&f) }

func probe() (int, time.Duration) {
	if f := persistProbe.Load(); f != nil {
		return (*f)()
	}
	return 0, 0
}

var (
	fanoutPersistBacklog = prometheus.NewGaugeFunc(prometheus.GaugeOpts{
		Name: "ws_fanout_persist_backlog",
		Help: "Events consumed and pushed live but not yet durably written to the replay outbox (their Kafka offsets are uncommitted).",
	}, func() float64 { n, _ := probe(); return float64(n) })

	fanoutPersistOldest = prometheus.NewGaugeFunc(prometheus.GaugeOpts{
		Name: "ws_fanout_persist_oldest_age_seconds",
		Help: "Age of the oldest event still waiting for a durable replay-outbox write (0 when none).",
	}, func() float64 { _, d := probe(); return d.Seconds() })
)

// ── Presence ─────────────────────────────────────────────────────────────────

// PresenceOfflineTotal counts what became of each deferred presence.offline.
// `broadcast` means the user stayed away for the whole grace period and org
// members were told; `suppressed` means they reconnected within it, which is a
// flap that no longer reaches anybody. A high suppressed share is the grace
// period doing its job; a high broadcast share with a short session length means
// real, repeated disconnects.
var PresenceOfflineTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
	Name: "ws_presence_offline_total",
	Help: "Deferred presence.offline decisions, by outcome.",
}, []string{"outcome"})

// PresenceTransitionsTotal counts presence transitions by what became of them:
// sent (delivered as an event to the org), coalesced (merged into a later
// transition for the same user inside the batching window), lookup_failed
// (the audience could not be resolved).
var PresenceTransitionsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
	Name: "ws_presence_transitions_total",
	Help: "Presence transitions, by outcome (sent|coalesced|lookup_failed).",
}, []string{"outcome"})

// PresenceRecipients is the audience size of each presence event sent — the
// per-transition fan-out that grows with organisation size.
var PresenceRecipients = prometheus.NewHistogram(prometheus.HistogramOpts{
	Name:    "ws_presence_event_recipients",
	Help:    "Recipients of each presence.online/offline event sent.",
	Buckets: []float64{1, 5, 25, 100, 500, 2000, 10000, 50000},
})

// PresenceSnapshotTotal counts hello presence-snapshot reads: miss (read Redis),
// hit (reused a recent read), shared (waited on a read already in flight),
// uncached (caching off).
var PresenceSnapshotTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
	Name: "ws_presence_snapshot_reads_total",
	Help: "Presence snapshot lookups for hello, by whether Redis was read.",
}, []string{"result"})

// Presence offline outcome label values.
const (
	PresenceOfflineBroadcast  = "broadcast"
	PresenceOfflineSuppressed = "suppressed"
)

func init() {
	prometheus.MustRegister(
		PresenceTransitionsTotal,
		PresenceRecipients,
		PresenceSnapshotTotal,
		FramesRejectedTotal,
		FrameAbuseClosesTotal,
		HelloDurationSeconds,
		FanoutEventAgeSeconds,
		FanoutDeliveryLatencySeconds,
		FanoutPersistDeferredTotal,
		FanoutParkedRecipientsTotal,
		FanoutParkFailuresTotal,
		ReplayOutcomesTotal,
		ParkingEnabled,
		TokenRenewLeadSeconds,
		PushRetriesTotal,
		RouteAbandonedTotal,
		routeStuck,
		fanoutCommitOutstanding,
		fanoutConsumerPaused,
		AckPostDurationSeconds,
		StageErrorsTotal,
		StageTerminalTotal,
		fanoutPersistBacklog,
		fanoutPersistOldest,
		PresenceOfflineTotal,
		TokenRenewRequestsTotal,
		TokenRenewalsTotal,
		TokenExpiryClosesTotal,
		AuthzClosesTotal,
		AuthzAnnouncementClosesTotal,
		ConnectionsRejectedTotal,
		ConnectionsShedTotal,
		SendBufferDepth,
		ReplayTruncatedTotal,
		FanoutEventsConsumed,
		FanoutRecipientsTotal,
		FanoutDeliveredTotal,
		FanoutDiscardedTotal,
		FanoutOutboxWritesTotal,
		FanoutEventsSkippedTotal,
		RouteRetriesTotal,
		FanoutRetriesTotal,
		PushSentTotal,
		PushRequestsTotal,
		PushUnroutableTotal,
		PushReceivedTotal,
		PushShedTotal,
		PushNodeExpiredTotal,
		NodeFanoutRequestsTotal,
		NodeFanoutRecipientsTotal,
		NodeFanoutUnroutableTotal,
		RouteCacheTotal,
		RedisOpsTotal,
		RedisOpDuration,
		SessionRevokeEventsTotal,
		SessionRevokeDisconnectsTotal,
		TurnCredentialsTotal,
	)
	// Pre-create the label combinations that matter, so a dashboard shows a
	// flat zero rather than "no data" before the first occurrence. A panel that
	// reads "no data" is ambiguous — nothing happened, or nothing is reporting?
	for _, r := range []string{"node", "per_user"} {
		ConnectionsRejectedTotal.WithLabelValues(r)
	}
	for _, r := range []string{"ok", "error"} {
		FanoutOutboxWritesTotal.WithLabelValues(r)
		PushSentTotal.WithLabelValues(r)
		PushRequestsTotal.WithLabelValues(r)
	}
	FanoutEventsSkippedTotal.WithLabelValues(SkipUnparseable)
	ParkingEnabled.Set(-1)
	for _, o := range []string{"ok", "unavailable", "auth", "bad_request", "too_soon", "cancelled"} {
		ReplayOutcomesTotal.WithLabelValues(o)
	}
	for _, r := range []string{"rejected", "timeout"} { // durable.ReasonRejected / ReasonTimeout
		FanoutParkedRecipientsTotal.WithLabelValues(r)
	}
	for _, r := range []string{
		"delivered", "missing", "legacy_header_path",
		"unauthorized", "legacy_rejected", "downgrade_rejected", "replayed", "replay_guard_full",
		"forbidden", "forbidden_type", "too_large",
	} {
		PushReceivedTotal.WithLabelValues(r)
	}
	for _, r := range []string{"ok", "error"} {
		NodeFanoutRequestsTotal.WithLabelValues(r)
	}
	for _, w := range []string{WhereLocal, WhereRemote} {
		NodeFanoutRecipientsTotal.WithLabelValues(w)
	}
	for _, c := range []string{CachePeer, CacheNodeAddr, CacheBlock} {
		for _, r := range []string{CacheHit, CacheMiss} {
			RouteCacheTotal.WithLabelValues(c, r)
		}
	}
	for _, p := range []string{PurposePresence, PurposeOutbox, PurposeNodes} {
		for _, r := range []string{"ok", "error"} {
			RedisOpsTotal.WithLabelValues(p, r)
		}
		// The histogram needs this too, and more urgently: a *Vec with no
		// children exports NOTHING — the metric family is absent from the
		// scrape entirely, not merely zero. The WSGatewayRedisSlow alert
		// queries ws_redis_op_duration_seconds_bucket by name, and a query
		// against a family Prometheus has never seen does not error, it
		// evaluates to empty and the alert silently never fires.
		RedisOpDuration.WithLabelValues(p)
	}
	for _, o := range []string{"sent", "coalesced", "lookup_failed"} {
		PresenceTransitionsTotal.WithLabelValues(o)
	}
	for _, r := range []string{"hit", "miss", "shared", "uncached"} {
		PresenceSnapshotTotal.WithLabelValues(r)
	}
	for _, r := range []string{"binary", "malformed", "oversize", "rate_limited", "duplicate", "queue_full", "user_hello_budget"} {
		FramesRejectedTotal.WithLabelValues(r)
	}
	for _, st := range []string{StageFanoutFetch, StageFanoutPersist, StageFanoutCommit, StageAckPost, StageHydrate, StageHello, StageFrame, StagePush} {
		for _, k := range []string{"timeout", "error"} {
			StageErrorsTotal.WithLabelValues(st, k)
		}
	}
	for _, st := range []string{StageAckPost, StageHydrate} {
		StageTerminalTotal.WithLabelValues(st)
	}
	for _, o := range []string{PresenceOfflineBroadcast, PresenceOfflineSuppressed} {
		PresenceOfflineTotal.WithLabelValues(o)
	}
	for _, t := range []string{TurnOffered, TurnUnavailable} {
		TurnCredentialsTotal.WithLabelValues(t)
	}
}

// Result maps an error to the `result` label. One helper so "ok"/"error" is
// spelled the same way everywhere.
func Result(err error) string {
	if err != nil {
		return "error"
	}
	return "ok"
}

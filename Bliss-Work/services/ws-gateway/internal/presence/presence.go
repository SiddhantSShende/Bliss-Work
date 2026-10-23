// Package presence broadcasts user online/offline transitions to every other
// member of an org in real time, so a teammate's avatar flips the instant they
// connect or disconnect — instead of waiting up to 20s for the next HTTP poll.
//
// Delivery model (mirrors internal/signal for RTC):
//
//   - On a user's FIRST connection (org-presence absent→present) the gateway
//     calls Online(); on their LAST disconnect (present→absent) it calls
//     Offline().
//   - The recipients — everyone currently online in that org — are resolved
//     ONCE, here, and the event is pushed to the gateway nodes that actually
//     hold them.
//
// ── What this replaced, and why it mattered twice ────────────────────────────
// This used to publish one event to a shared Redis "presence:events" channel
// that every gateway node subscribed to. Each node then called OnlineUserIDs
// for the affected org and fanned out to whichever of those users it held.
//
// That is a broadcast, and it was expensive in two separate ways. Every node
// received every presence transition in the platform — so the message rate
// scaled with node count. And, worse, EVERY NODE ran its own OnlineUserIDs: a
// single avatar flipping in a ten-thousand-person organisation meant twenty
// nodes each reaping and reading a ten-thousand-member sorted set. The Redis
// read amplification was N times the transport amplification.
//
// Resolving recipients once at the publisher collapses both. It also survives
// clustering, which the pub/sub form could not: classic Redis pub/sub is
// delivered to every node of a cluster whatever the channel name hashes to.
//
// The cost moved rather than vanishing — the publisher now pays for the
// recipient lookup on the connect/disconnect path instead of every node paying
// afterwards. That is a strictly smaller total, but it does mean a very large
// organisation makes one large read per transition. Bounding THAT is a
// data-model question (a presence subscription rather than an org-wide
// broadcast), not a transport one, and it is not solved here.
//
// Presence is ephemeral: events are never persisted to the replay outbox. A
// reconnecting client receives a fresh presence.snapshot on hello (see
// server.onHello), which is authoritative, so it can never act on stale state.
package presence

import (
	"context"
	"encoding/json"
	"log/slog"
	"time"

	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/push"
	"github.com/task-board/ws-gateway/internal/store"
)

// Event types pushed to clients. These mirror the PresenceOnline/PresenceOffline
// /PresenceSnapshot zod schemas in packages/shared/src/types/events.ts.
const (
	typeOnline   = "presence.online"
	typeOffline  = "presence.offline"
	typeSnapshot = "presence.snapshot"
)

// event is the wire envelope for the online/offline transitions. It matches the
// shared zod `envelope` (eventId, orgId, occurredAt) plus userId. The snapshot
// uses its own struct (below) because its `online` array must ALWAYS be present
// — omitempty would drop an empty set and break the client's z.array() parse.
type event struct {
	Type       string `json:"type"`
	EventID    string `json:"eventId"`
	OrgID      string `json:"orgId"`
	OccurredAt string `json:"occurredAt"`
	UserID     string `json:"userId"`
}

// snapshotEvent matches the PresenceSnapshot zod schema. `online` has NO
// omitempty so an empty org online set serializes to [] (never null/absent).
type snapshotEvent struct {
	Type       string   `json:"type"`
	EventID    string   `json:"eventId"`
	OrgID      string   `json:"orgId"`
	OccurredAt string   `json:"occurredAt"`
	Online     []string `json:"online"`
}

// Broadcaster resolves the audience for presence transitions and delivers them.
//
// ── What a transition costs, and what is done about it ───────────────────────
// Per transition: one read of the org's whole online set (O(N), a reap write plus
// a range read), one node lookup per recipient when other gateways exist, and one
// frame per online member. The frames are the product and stay; the reads are
// overhead, and used to be paid once per transition — so a restart, a deploy or a
// morning rush that moves K people in the same org paid K full-set reads.
//
// Transitions are therefore coalesced per org (see batch.go): everything that
// arrives within a short window is resolved against ONE read of the online set,
// and a user who flaps inside the window is announced once, in their final state.
// Ordering per user is preserved (latest wins), nothing is dropped, and the wire
// protocol is unchanged.
type Broadcaster struct {
	hub    *hub.Hub
	store  *store.Store
	fanout *push.Fanout
	log    *slog.Logger

	batch *batcher
	snaps *snapshotCache
}

// Options tune a Broadcaster. The zero value coalesces nothing and caches
// nothing, which is the original behaviour.
type Options struct {
	// BatchWindow is how long transitions for one org are gathered before being
	// delivered. 0 delivers each immediately.
	BatchWindow time.Duration
	// SnapshotTTL is how long an org's online set is reused across hellos.
	SnapshotTTL time.Duration
}

// New constructs a Broadcaster. `fanout` may be nil in tests, in which case
// transitions reach only this node's sockets.
func New(h *hub.Hub, st *store.Store, f *push.Fanout, log *slog.Logger) *Broadcaster {
	return NewWithOptions(h, st, f, log, Options{})
}

// NewWithOptions is New with batching and snapshot caching configured.
func NewWithOptions(h *hub.Hub, st *store.Store, f *push.Fanout, log *slog.Logger, opt Options) *Broadcaster {
	b := &Broadcaster{hub: h, store: st, fanout: f, log: log}
	b.batch = newBatcher(opt.BatchWindow, b.deliver)
	b.snaps = newSnapshotCache(opt.SnapshotTTL, st.OnlineUserIDs)
	return b
}

func nowRFC3339() string { return time.Now().UTC().Format(time.RFC3339Nano) }

// Online publishes a presence.online transition for userID within orgID.
func (b *Broadcaster) Online(ctx context.Context, orgID, userID string) {
	b.publish(ctx, typeOnline, orgID, userID)
}

// Offline publishes a presence.offline transition for userID within orgID.
func (b *Broadcaster) Offline(ctx context.Context, orgID, userID string) {
	b.publish(ctx, typeOffline, orgID, userID)
}

// Stop delivers everything still waiting and makes later transitions immediate.
// For graceful shutdown: nothing would flush them afterwards.
func (b *Broadcaster) Stop() { b.batch.stop() }

func (b *Broadcaster) publish(ctx context.Context, typ, orgID, userID string) {
	// Any transition makes a cached online set wrong from this moment on.
	b.snaps.invalidate(orgID)
	b.batch.add(ctx, orgID, userID, typ)
}

// deliver sends a batch of transitions for one org: ONE read of the online set
// resolves the audience for all of them.
//
// Recipients = everyone currently online in the org. For a presence.offline the
// subject has already been removed from the set, so they are naturally excluded;
// everyone else gets the event and flips the avatar. A presence.online is also
// echoed to its subject, as it always was: their hello snapshot may have been read
// before their own registration landed.
func (b *Broadcaster) deliver(ctx context.Context, orgID string, transitions map[string]string) {
	ids, err := b.store.OnlineUserIDs(ctx, orgID)
	if err != nil {
		metrics.PresenceTransitionsTotal.WithLabelValues("lookup_failed").Add(float64(len(transitions)))
		b.log.Warn("presence recipients lookup failed", "org", orgID, "err", err)
		return
	}
	if len(ids) == 0 {
		return
	}
	for userID, typ := range transitions {
		raw, err := json.Marshal(event{
			Type:       typ,
			EventID:    uuid.NewString(),
			OrgID:      orgID,
			OccurredAt: nowRFC3339(),
			UserID:     userID,
		})
		if err != nil {
			continue
		}
		audience := ids
		metrics.PresenceTransitionsTotal.WithLabelValues("sent").Inc()
		metrics.PresenceRecipients.Observe(float64(len(audience)))
		if b.fanout == nil {
			// Same-node only (tests, or a single-gateway deployment where there is
			// nowhere else a socket could be).
			for _, uid := range audience {
				b.hub.Fanout(uid, raw)
			}
			continue
		}
		b.fanout.Deliver(ctx, audience, raw)
	}
}

// SnapshotRaw builds a presence.snapshot frame carrying the org's full online
// set. Sent directly to a single socket on hello (not via pub/sub).
func (b *Broadcaster) SnapshotRaw(orgID string, online []string) ([]byte, error) {
	if online == nil {
		online = []string{}
	}
	return json.Marshal(snapshotEvent{
		Type:       typeSnapshot,
		EventID:    uuid.NewString(),
		OrgID:      orgID,
		OccurredAt: nowRFC3339(),
		Online:     online,
	})
}

// OnlineSnapshot returns the org's online set as a presence.snapshot frame for
// one socket. The set itself may be shared with other hellos arriving at the same
// moment (a reconnect storm asks the same question hundreds of times); the frame,
// with its own eventId, is always built fresh — a client dedupes on eventId, so
// reusing one across reconnects would make it discard the second snapshot.
func (b *Broadcaster) OnlineSnapshot(ctx context.Context, orgID string) ([]byte, error) {
	ids, err := b.snaps.get(ctx, orgID)
	if err != nil {
		return nil, err
	}
	return b.SnapshotRaw(orgID, ids)
}

// NOTE: there is deliberately no RunSubscriber any more.
//
// Every node used to run one, consuming a shared Redis channel that carried
// every presence transition in the platform, and each node then ran its own
// OnlineUserIDs for the affected org. Recipients are now resolved once by the
// publisher and pushed only to the nodes that hold them, so there is nothing
// left for a per-node subscriber to do.

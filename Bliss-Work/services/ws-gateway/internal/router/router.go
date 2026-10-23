// Package router turns one fan-out event into the set of pushes that deliver
// it, and nothing more.
//
// This is the piece that replaces broadcast. The old shape had every gateway
// pod do all of this for every event and then throw most of it away; here it
// happens once, in a service that holds no sockets, and each gateway is sent
// only the users it actually has.
//
// The order of operations is load-bearing:
//
//  1. write the replay outbox   — durability first, so a push that never
//     lands is recovered on reconnect
//  2. read the routing table    — who is online, and where
//  3. push to each node once    — batched per node, not per recipient
//
// Reversing 1 and 3 would open a window where a delivery is on the wire but not
// yet recoverable, which is precisely the case a crash would expose.
package router

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"sync"
	"sync/atomic"
	"time"

	"github.com/task-board/ws-gateway/internal/contract"
	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/push"
	"github.com/task-board/ws-gateway/internal/safego"
)

// maxParallelPushes bounds how many nodes are pushed to concurrently for a
// single event. Sequential would make one slow node delay every other node's
// delivery; unbounded would let a large fleet open a connection per node per
// event. In practice the fleet is smaller than this and everything runs at once.
const maxParallelPushes = 16

// Store is the slice of the Redis store the router needs.
//
// An interface rather than the concrete *store.Store so the routing logic can
// be tested against a fake — the alternative is a live Redis for what is
// fundamentally a grouping problem.
// ForgetNodeAddr is here because NodeAddrs is served from an in-process cache.
// A push that fails is the strongest evidence available that a cached address no
// longer points at a live pod, so it is invalidated rather than served until its
// TTL runs out — this is the highest-volume push path in the system, so retrying
// a dead address for the rest of the TTL is the expensive version of the
// mistake.
type Store interface {
	AppendOutboxMulti(ctx context.Context, userIDs []string, scoreMs int64, raw []byte) error
	NodesForUsers(ctx context.Context, userIDs []string) (map[string][]string, error)
	NodeAddrs(ctx context.Context, nodeIDs []string) (map[string]string, error)
	ForgetNodeAddr(nodeID string)
}

// Pusher sends a batch to one node. Satisfied by *push.Client.
type Pusher interface {
	Push(ctx context.Context, addr string, deliveries []push.Delivery) (push.Result, error)
}

// outboxChunk is how many recipients one pipelined outbox write covers, and
// outboxParallel how many chunks of one event are written at once. A 20,000-member
// channel used to be a single 60,000-command pipeline held in memory and replied to
// as one unit; in chunks it is bounded, overlaps its round trips, and a failure
// costs one chunk's retry rather than the whole write. (The same limits the
// broadcast consumer uses.)
const (
	outboxChunk    = 500
	outboxParallel = 4
)

// Router routes events to the nodes holding their recipients.
type Router struct {
	store Store
	push  Pusher
	log   *slog.Logger
	async *asyncPush // nil: pushes are sent inline, before Route returns

	lastOK atomic.Int64 // unix nanos of the last outbox write that landed
}

// New builds a Router that sends its pushes before Route returns.
func New(st Store, p Pusher, log *slog.Logger) *Router {
	return &Router{store: st, push: p, log: log}
}

// WithAsyncPush makes the router hand pushes to bounded per-node queues, drained
// by workers that live until ctx ends, instead of waiting for them.
//
// A push is best-effort by design: by the time it is attempted every recipient's
// copy is durable in their replay outbox, and the router already does not retry a
// failed one. Waiting for it bought nothing but a coupling — one gateway pod that
// is slow to answer (the push client's timeout is 5 s) held up the consumer, and
// with it the delivery of every other event on that replica's partitions, to pods
// that were perfectly healthy. Queued per node, a slow pod only delays and then
// sheds its own pushes (counted; replayed from the outbox on reconnect), and
// pushes to one node still go out in event order.
func (r *Router) WithAsyncPush(ctx context.Context) *Router {
	r.async = newAsyncPush(ctx, r)
	return r
}

// Job is one event partway through being routed. A retry resumes it where the
// last attempt stopped — the recipient chunks whose outbox write is still owed —
// instead of rewriting everything.
type Job struct {
	ev         contract.Event
	recipients []string
	payload    []byte // what sockets receive
	outbox     []byte // what the replay outbox stores (possibly a compact reference)
	score      int64

	// pending are the recipient chunks whose outbox write is still owed.
	pending [][]string
	// refusals counts, per owed recipient, the consecutive attempts Redis refused
	// their write outright (see durable.Rejected).
	refusals map[string]int
	// hadSuccess records that the LATEST attempt landed a write (not sticky: an
	// earlier success is not evidence that Redis is up now).
	hadSuccess bool
}

func (j *Job) Type() string    { return j.ev.Type }
func (j *Job) EventID() string { return j.ev.EventID }
func (j *Job) Score() int64    { return j.score }
func (j *Job) Outbox() []byte  { return j.outbox }

// Owed is how many recipients' outbox writes are still owed.
func (j *Job) Owed() int {
	n := 0
	for _, ch := range j.pending {
		n += len(ch)
	}
	return n
}

// OwedUsers lists them.
func (j *Job) OwedUsers() []string { return flatten(j.pending) }

// Refusals is each owed recipient's current run of consecutive refusals.
func (j *Job) Refusals() map[string]int { return j.refusals }

// HadSuccess reports whether the latest attempt landed a write.
func (j *Job) HadSuccess() bool { return j.hadSuccess }

// Parked removes recipients whose write has been parked from what is owed.
func (j *Job) Parked(users []string) { j.pending = without(j.pending, users) }

// Prepare decodes raw and computes its recipients. ok is false for an event that
// must simply be skipped — unparseable, or addressed to no one — so its offset is
// free to move.
func (r *Router) Prepare(raw []byte) (j *Job, ok bool) {
	var ev contract.Event
	if err := json.Unmarshal(raw, &ev); err != nil {
		// Permanent: the same bytes will never parse. Skipped (and counted), not
		// retried — retrying would wedge the partition on one poison message.
		metrics.FanoutEventsSkippedTotal.WithLabelValues(metrics.SkipUnparseable).Inc()
		r.log.Warn("skip unparseable event", "err", err)
		return nil, false
	}
	recipients := ev.RecipientsOf()
	if len(recipients) == 0 {
		return nil, false // internal-only or unknown type; never pushed to a socket
	}
	metrics.FanoutRecipientsTotal.Add(float64(len(recipients)))

	// Recipients are resolved; the routing metadata has done its job. Strip it
	// before anything below stores or transmits a per-recipient copy.
	//
	// Routing the event properly (this file) removes the per-POD duplication but
	// NOT the per-recipient one: a channel roster shipped inside the event is
	// still written into every member's outbox, which is O(N²) in roster size.
	// Both fan-out modes need this, which is why it lives in contract.
	payload := contract.DeliveryPayload(raw)
	return &Job{
		ev: ev, recipients: recipients, payload: payload,
		// The outbox may store a smaller reference instead (message.created only —
		// see contract.TryCompact); Dispatch always sends the full `payload` to
		// sockets, never the outbox copy — a socket has no reconstruction step.
		outbox:  contract.TryCompact(&ev, payload),
		score:   contract.EpochMs(ev.OccurredAt),
		pending: chunk(recipients, outboxChunk),
	}, true
}

// Route delivers one raw event, attempting each stage once.
//
// The return value is the caller's commit decision, so it has to be exact:
//
//   - nil means the event is DONE: delivered, or deliberately skipped because no
//     retry could ever make it deliverable (unparseable, or addressed to no one).
//     The offset may move.
//   - an error means a dependency failed transiently (Redis for the outbox write,
//     the routing table or node addresses) and the event is NOT done. The
//     caller must retry it and must not commit past it.
//
// Consumer does not call this: it drives Prepare, Persist and Dispatch itself so a
// retry resumes where the last attempt stopped and the outcome of each stage can
// be bounded and parked separately. Route is the one-shot form.
//
// A failed push to a gateway is deliberately NOT an error here. By then every
// recipient's copy is durably in their replay outbox, so a dead pod costs that
// pod's users a reconnect, not a message — and retrying would stall the whole
// partition behind one pod that is mid-restart.
func (r *Router) Route(ctx context.Context, raw []byte) error {
	j, ok := r.Prepare(raw)
	if !ok {
		return nil
	}
	// 1. Durability. Not "keep going" on failure: pushing now would deliver to live
	// sockets but leave the event out of replay, and the offset would then be
	// committed past it for everyone who was not connected at this moment.
	if err := r.Persist(ctx, j); err != nil {
		return fmt.Errorf("append outbox for %d recipients: %w", j.Owed(), err)
	}
	// 2 and 3. Where is everyone, and push.
	return r.Dispatch(ctx, j)
}

// Dispatch looks up where the recipients are connected and pushes to each node.
// The event must already be durable. An error means the lookup failed (Redis);
// pushes themselves never produce one.
func (r *Router) Dispatch(ctx context.Context, j *Job) error {
	recipients := j.recipients
	nodesByUser, err := r.store.NodesForUsers(ctx, recipients)
	if err != nil {
		return fmt.Errorf("routing lookup for %d recipients: %w", len(recipients), err)
	}

	// Recipients with no live node anywhere. Counted separately from delivery
	// failures because it is the ordinary state of an offline user, not a
	// fault — their events wait in the outbox until they reconnect.
	if unroutable := len(recipients) - countRouted(nodesByUser, recipients); unroutable > 0 {
		metrics.PushUnroutableTotal.Add(float64(unroutable))
	}

	byNode := groupByNode(recipients, nodesByUser, j.payload)
	if len(byNode) == 0 {
		return nil // the whole audience is offline; nothing to send
	}

	nodeIDs := make([]string, 0, len(byNode))
	for id := range byNode {
		nodeIDs = append(nodeIDs, id)
	}
	addrs, err := r.store.NodeAddrs(ctx, nodeIDs)
	if err != nil {
		return fmt.Errorf("node address lookup for %d nodes: %w", len(nodeIDs), err)
	}
	// producer stamp → handed to the push stage (durable, routed, about to be sent).
	if at, err := time.Parse(time.RFC3339Nano, j.ev.OccurredAt); err == nil {
		metrics.FanoutDeliveryLatencySeconds.Observe(time.Since(at).Seconds())
	}
	if r.async != nil {
		r.async.dispatch(byNode, addrs)
		return nil
	}
	r.pushAll(ctx, byNode, addrs)
	return nil
}

// Persist writes the event to the replay outbox of every recipient still owed,
// one pipelined call per chunk, outboxParallel chunks at a time. Every chunk is
// attempted even if one fails — the write is an idempotent ZADD, so a retry
// repeats it harmlessly, and the chunks that landed are not wasted. What a failure
// leaves in the job is exactly what is still owed: a write that names its failed
// users (the real store's does) costs only those users a retry.
func (r *Router) Persist(ctx context.Context, j *Job) error {
	if len(j.pending) == 0 {
		return nil
	}
	errs := make([]error, len(j.pending))
	sem := make(chan struct{}, outboxParallel)
	var wg sync.WaitGroup
	for i, ch := range j.pending {
		wg.Add(1)
		sem <- struct{}{}
		go func() {
			defer wg.Done()
			defer func() { <-sem }()
			err := r.store.AppendOutboxMulti(ctx, ch, j.score, j.outbox)
			bad := 0
			if err != nil {
				failed, _ := durable.Split(err, ch)
				bad = len(failed)
			}
			metrics.FanoutOutboxWritesTotal.WithLabelValues(metrics.Result(nil)).Add(float64(len(ch) - bad))
			if err != nil {
				metrics.FanoutOutboxWritesTotal.WithLabelValues(metrics.Result(err)).Add(float64(bad))
				metrics.StageError(metrics.StageFanoutPersist, err)
			}
			errs[i] = err
		}()
	}
	wg.Wait()

	var firstErr error
	var owed [][]string
	var exact []string
	landed := false // some write in THIS call reached Redis
	var rejected []string
	for i, err := range errs {
		if err == nil {
			landed = true
			continue
		}
		if firstErr == nil {
			firstErr = err
		}
		users, rej := durable.Split(err, j.pending[i])
		if len(users) < len(j.pending[i]) {
			landed = true // part of the chunk landed
		}
		if _, ok := durable.AsPartial(err); ok {
			exact = append(exact, users...)
			rejected = append(rejected, rej...)
			continue
		}
		owed = append(owed, j.pending[i])
	}
	if len(exact) > 0 {
		owed = append(owed, chunk(exact, outboxChunk)...)
	}
	j.pending = owed
	j.hadSuccess = landed
	j.refusals = durable.NextRefusals(j.refusals, rejected)
	if landed {
		r.lastOK.Store(time.Now().UnixNano())
	}
	return firstErr
}

// RecentlyWrote reports whether an outbox write landed within d: evidence that
// Redis is taking writes, which is what separates "this recipient's key is
// broken" from "Redis is down".
func (r *Router) RecentlyWrote(d time.Duration) bool {
	return time.Since(time.Unix(0, r.lastOK.Load())) < d
}

// chunk splits ids into groups of at most n.
func chunk(ids []string, n int) [][]string {
	var out [][]string
	for len(ids) > n {
		out = append(out, ids[:n:n])
		ids = ids[n:]
	}
	return append(out, ids)
}

func flatten(chunks [][]string) []string {
	var out []string
	for _, ch := range chunks {
		out = append(out, ch...)
	}
	return out
}

// without returns chunks minus the users in drop, re-chunked.
func without(chunks [][]string, drop []string) [][]string {
	gone := make(map[string]struct{}, len(drop))
	for _, u := range drop {
		gone[u] = struct{}{}
	}
	var keep []string
	for _, ch := range chunks {
		for _, u := range ch {
			if _, ok := gone[u]; !ok {
				keep = append(keep, u)
			}
		}
	}
	if len(keep) == 0 {
		return nil
	}
	return chunk(keep, outboxChunk)
}

// pushAll fans the per-node batches out concurrently, bounded.
func (r *Router) pushAll(ctx context.Context, byNode map[string][]push.Delivery, addrs map[string]string) {
	sem := make(chan struct{}, maxParallelPushes)
	var wg sync.WaitGroup
	for nodeID, deliveries := range byNode {
		addr, ok := addrs[nodeID]
		if !ok {
			// The node's registration expired between the presence read and
			// here — it died, or is mid-restart. Its users' events are in the
			// outbox and replay on reconnect. Counted on its own series, not
			// folded into PushSentTotal{error}: no HTTP push was attempted, so
			// this is the ordinary "node already gone" case, not evidence that
			// a live-looking node failed to answer (see PushNodeExpiredTotal).
			metrics.PushNodeExpiredTotal.Add(float64(len(deliveries)))
			continue
		}
		wg.Add(1)
		sem <- struct{}{}
		go func(nodeID, addr string, ds []push.Delivery) {
			defer wg.Done()
			defer func() { <-sem }()

			// Guarded rather than let a panic here take down the process: this
			// goroutine already owns wg.Done()/sem release above (still needed
			// after a recovered panic), so only the push itself is wrapped.
			safego.Guard(r.log, "router.pushAll.node", func() {
				_, err := r.push.Push(ctx, addr, ds)
				res := metrics.Result(err)
				metrics.PushRequestsTotal.WithLabelValues(res).Inc()
				metrics.PushSentTotal.WithLabelValues(res).Add(float64(len(ds)))
				if err != nil {
					metrics.StageError(metrics.StagePush, err)
					r.log.Warn("push failed", "addr", addr, "deliveries", len(ds), "err", err)
					// The address is cached; a failure says it may be stale. See Store.
					r.store.ForgetNodeAddr(nodeID)
				}
			})
		}(nodeID, addr, deliveries)
	}
	wg.Wait()
}

// groupByNode turns a recipient list plus a routing table into one batch per
// node, which is the shape that makes this a routed fan-out rather than a
// per-recipient one: a node holding forty of the recipients gets ONE request.
//
// A user connected on two nodes (a laptop and a phone) appears in both batches;
// each node fans out only to the sockets it holds.
func groupByNode(
	recipients []string, nodesByUser map[string][]string, raw []byte,
) map[string][]push.Delivery {
	byNode := make(map[string][]push.Delivery)
	for _, uid := range recipients {
		for _, nodeID := range nodesByUser[uid] {
			byNode[nodeID] = append(byNode[nodeID], push.Delivery{
				UserID: uid,
				// Every delivery shares the same backing array. json.Marshal
				// only reads it, and it is never mutated after this point, so
				// copying per recipient would allocate the event once per
				// member of a large channel for no benefit.
				Payload: raw,
			})
		}
	}
	return byNode
}

// countRouted returns how many recipients had at least one live node.
func countRouted(nodesByUser map[string][]string, recipients []string) int {
	n := 0
	for _, uid := range recipients {
		if len(nodesByUser[uid]) > 0 {
			n++
		}
	}
	return n
}

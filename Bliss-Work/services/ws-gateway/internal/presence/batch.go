package presence

import (
	"context"
	"log/slog"
	"runtime/debug"
	"sync"
	"time"

	"github.com/task-board/ws-gateway/internal/metrics"
)

// maxPendingPerOrg bounds the transitions held for one org. A batch this large is
// flushed at once rather than waiting out the window, so memory is bounded by
// (orgs with traffic) × this, whatever the arrival rate.
const maxPendingPerOrg = 5000

// deliverTimeout bounds one batch's delivery (one Redis read plus the pushes).
const deliverTimeout = 10 * time.Second

// batcher coalesces presence transitions per org.
//
// Within a window, a user's transitions collapse to the LAST one: online →
// offline → online is announced once, as online. The final state is always sent,
// never dropped — clients treat each event as "set this user to X", so receiving
// only the last is equivalent to receiving all of them, and a state that did not
// change from a recipient's point of view is a harmless repeat.
//
// Delivery is serialised per org: while one batch is being delivered, new
// transitions accumulate and go out in the next, so two batches can never overtake
// each other and reorder a user's events. There is at most one timer and one
// delivery in flight per org, so no goroutines pile up behind a slow Redis.
type batcher struct {
	window  time.Duration
	deliver func(ctx context.Context, orgID string, transitions map[string]string)

	mu       sync.Mutex
	orgs     map[string]*orgQueue
	stopped  bool
	inflight sync.WaitGroup // deliveries running now
}

type orgQueue struct {
	pending    map[string]string // userID → latest type
	timer      *time.Timer       // armed while scheduled
	scheduled  bool
	delivering bool // a delivery is in flight
}

func newBatcher(window time.Duration, deliver func(context.Context, string, map[string]string)) *batcher {
	return &batcher{window: window, deliver: deliver, orgs: make(map[string]*orgQueue)}
}

func (b *batcher) add(ctx context.Context, orgID, userID, typ string) {
	b.mu.Lock()
	if b.window <= 0 || b.stopped {
		b.mu.Unlock()
		// Immediate path (batching off, or shutting down). Uses the caller's
		// context, like the original implementation did.
		b.deliver(ctx, orgID, map[string]string{userID: typ})
		return
	}
	q := b.orgs[orgID]
	if q == nil {
		q = &orgQueue{pending: make(map[string]string)}
		b.orgs[orgID] = q
	}
	if _, merged := q.pending[userID]; merged {
		metrics.PresenceTransitionsTotal.WithLabelValues("coalesced").Inc()
	}
	q.pending[userID] = typ
	full := len(q.pending) >= maxPendingPerOrg
	if !q.delivering && (!q.scheduled || full) {
		d := b.window
		if full {
			d = 0
		}
		b.arm(orgID, q, d)
	}
	b.mu.Unlock()
}

// arm schedules a flush; b.mu must be held.
func (b *batcher) arm(orgID string, q *orgQueue, d time.Duration) {
	if q.timer != nil {
		q.timer.Stop()
	}
	q.scheduled = true
	q.timer = time.AfterFunc(d, func() { b.flush(orgID) })
}

// flush delivers one org's pending transitions, then re-arms if more arrived
// meanwhile.
func (b *batcher) flush(orgID string) {
	b.mu.Lock()
	q := b.orgs[orgID]
	if q == nil || q.delivering || len(q.pending) == 0 {
		if q != nil {
			q.scheduled = false
		}
		b.mu.Unlock()
		return
	}
	batch := q.pending
	q.pending = make(map[string]string)
	q.scheduled, q.delivering = false, true
	b.inflight.Add(1)
	b.mu.Unlock()

	ctx, cancel := context.WithTimeout(context.Background(), deliverTimeout)
	b.deliverGuarded(ctx, orgID, batch)
	cancel()

	b.mu.Lock()
	b.inflight.Done()
	q.delivering = false
	switch {
	case len(q.pending) > 0 && !b.stopped:
		b.arm(orgID, q, b.window)
	case len(q.pending) == 0:
		delete(b.orgs, orgID) // idle orgs hold no state
	}
	b.mu.Unlock()
}

// deliverGuarded runs a delivery from the timer goroutine, where an unrecovered
// panic would kill the process (and, were it recovered elsewhere, leave the org's
// `delivering` flag set for ever and hang stop()). The batch is lost to the panic;
// the next one proceeds.
func (b *batcher) deliverGuarded(ctx context.Context, orgID string, batch map[string]string) {
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic recovered delivering a presence batch", "org", orgID, "panic", r, "stack", string(debug.Stack()))
		}
	}()
	b.deliver(ctx, orgID, batch)
}

// stop delivers everything pending, waits for in-flight deliveries, and makes
// later transitions immediate.
func (b *batcher) stop() {
	b.mu.Lock()
	b.stopped = true
	for _, q := range b.orgs {
		if q.timer != nil {
			q.timer.Stop()
		}
		q.scheduled = false
	}
	b.mu.Unlock()

	// A delivery already running may leave transitions behind it, so alternate:
	// flush what is idle, wait for what is running, until nothing is pending.
	for {
		b.mu.Lock()
		var rest []string
		for org, q := range b.orgs {
			if len(q.pending) > 0 && !q.delivering {
				rest = append(rest, org)
			}
		}
		b.mu.Unlock()
		if len(rest) == 0 {
			break
		}
		for _, org := range rest {
			b.flush(org)
		}
	}
	b.inflight.Wait()
	b.mu.Lock()
	leftover := false
	for _, q := range b.orgs {
		leftover = leftover || len(q.pending) > 0
	}
	b.mu.Unlock()
	if leftover {
		b.stop()
	}
}

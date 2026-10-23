package router

import (
	"context"
	"errors"
	"fmt"
	"sort"
	"sync"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus/testutil"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/shared-backoff"
	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/push"
)

// Recovery behaviour of the routed consumer: a recipient Redis refuses is parked
// and the partition moves on; a general outage is waited out without parking or
// losing anything; a routing lookup that never recovers abandons only the live
// push; a gateway node that is down costs only its own users a reconnect. Every
// test also pins what the commit point does.

// ── a world: Redis + the gateway fleet ───────────────────────────────────────

type partialErr struct{ failed, rejected []string }

func (e *partialErr) Error() string           { return fmt.Sprintf("partial: %v", e.failed) }
func (e *partialErr) FailedUsers() []string   { return e.failed }
func (e *partialErr) RejectedUsers() []string { return e.rejected }

type world struct {
	mu         sync.Mutex
	outbox     map[string]map[string]bool // user → event ids written
	reject     map[string]bool            // users Redis refuses
	unavail    map[string]bool            // users whose shard is down
	down       bool                       // everything fails
	lookupDown bool                       // routing lookups fail
	batches    [][]string                 // every AppendOutboxMulti call's users
	nodeOf     func(user string) string
}

func newWorld() *world {
	return &world{outbox: map[string]map[string]bool{}, reject: map[string]bool{}, unavail: map[string]bool{},
		nodeOf: func(string) string { return "node-1" }}
}

func (w *world) set(f func()) { w.mu.Lock(); f(); w.mu.Unlock() }

func (w *world) AppendOutboxMulti(_ context.Context, users []string, _ int64, raw []byte) error {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.batches = append(w.batches, append([]string(nil), users...))
	if w.down {
		return errRedis
	}
	var failed, rejected []string
	for _, u := range users {
		switch {
		case w.reject[u]:
			failed, rejected = append(failed, u), append(rejected, u)
		case w.unavail[u]:
			failed = append(failed, u)
		default:
			if w.outbox[u] == nil {
				w.outbox[u] = map[string]bool{}
			}
			w.outbox[u][string(raw)] = true
		}
	}
	if len(failed) > 0 {
		return &partialErr{failed, rejected}
	}
	return nil
}

func (w *world) NodesForUsers(_ context.Context, users []string) (map[string][]string, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.down || w.lookupDown {
		return nil, errRedis
	}
	m := map[string][]string{}
	for _, u := range users {
		m[u] = []string{w.nodeOf(u)}
	}
	return m, nil
}

func (w *world) NodeAddrs(_ context.Context, ids []string) (map[string]string, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.down {
		return nil, errRedis
	}
	m := map[string]string{}
	for _, id := range ids {
		m[id] = "http://" + id
	}
	return m, nil
}

func (w *world) ForgetNodeAddr(string) {}

func (w *world) has(user string) int {
	w.mu.Lock()
	defer w.mu.Unlock()
	return len(w.outbox[user])
}

func (w *world) batchCount() int { w.mu.Lock(); defer w.mu.Unlock(); return len(w.batches) }

// fleet is the gateway nodes: per-address behaviour, and what each received.
type fleet struct {
	mu        sync.Mutex
	failFirst map[string]int  // addr → fail this many pushes, then succeed
	dead      map[string]bool // addr → always 503
	refuse    map[string]bool // addr → always 403
	attempts  map[string]int
	got       map[string][]string // addr → "user" per delivery, in arrival order
}

func newFleet() *fleet {
	return &fleet{failFirst: map[string]int{}, dead: map[string]bool{}, refuse: map[string]bool{}, attempts: map[string]int{}, got: map[string][]string{}}
}

func (f *fleet) Push(_ context.Context, addr string, ds []push.Delivery) (push.Result, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.attempts[addr]++
	switch {
	case f.refuse[addr]:
		return push.Result{}, &push.StatusError{Addr: addr, Status: 403}
	case f.dead[addr]:
		return push.Result{}, &push.StatusError{Addr: addr, Status: 503}
	case f.failFirst[addr] > 0:
		f.failFirst[addr]--
		return push.Result{}, &push.StatusError{Addr: addr, Status: 503}
	}
	for _, d := range ds {
		f.got[addr] = append(f.got[addr], d.UserID)
	}
	return push.Result{Accepted: len(ds)}, nil
}

func (f *fleet) received(addr string) []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]string(nil), f.got[addr]...)
}
func (f *fleet) tries(addr string) int { f.mu.Lock(); defer f.mu.Unlock(); return f.attempts[addr] }

type memParker struct {
	mu   sync.Mutex
	recs []durable.Record
	fail error
}

func (m *memParker) Park(_ context.Context, rec durable.Record) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.fail != nil {
		return m.fail
	}
	m.recs = append(m.recs, rec)
	return nil
}
func (m *memParker) setFail(err error) { m.mu.Lock(); m.fail = err; m.mu.Unlock() }
func (m *memParker) parked() []string {
	m.mu.Lock()
	defer m.mu.Unlock()
	var out []string
	for _, r := range m.recs {
		out = append(out, r.Recipients...)
	}
	sort.Strings(out)
	return out
}

func chEvent(id string, members ...string) []byte {
	q := ""
	for i, m := range members {
		if i > 0 {
			q += ","
		}
		q += fmt.Sprintf("%q", m)
	}
	return []byte(fmt.Sprintf(`{"type":"channel.message.created","eventId":%q,"occurredAt":"2026-10-23T09:00:00Z","members":[%s]}`, id, q))
}

type recReader struct {
	mu      sync.Mutex
	feed    chan kafka.Message
	commits []int64
}

func newRecReader(msgs ...kafka.Message) *recReader {
	r := &recReader{feed: make(chan kafka.Message, 1024)}
	for _, m := range msgs {
		r.feed <- m
	}
	return r
}

func (r *recReader) FetchMessage(ctx context.Context) (kafka.Message, error) {
	select {
	case m := <-r.feed:
		return m, nil
	case <-ctx.Done():
		return kafka.Message{}, ctx.Err()
	}
}
func (r *recReader) CommitMessages(_ context.Context, msgs ...kafka.Message) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	for _, m := range msgs {
		r.commits = append(r.commits, m.Offset)
	}
	return nil
}
func (r *recReader) Close() error { return nil }
func (r *recReader) committed() []int64 {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]int64(nil), r.commits...)
}
func (r *recReader) last() int64 {
	c := r.committed()
	if len(c) == 0 {
		return -1
	}
	return c[len(c)-1]
}

func msgAt(offset int64, v []byte) kafka.Message {
	return kafka.Message{Topic: "t", Partition: 0, Offset: offset, Value: v}
}

var fastPark = durable.ParkPolicy{RejectedAttempts: 3, After: 200 * time.Millisecond}

// giveUpForTest is the routing-lookup give-up window fastEverything installs.
var giveUpForTest = 300 * time.Millisecond

func fastEverything(t *testing.T) {
	t.Helper()
	oRetry, oPush, oGive := routeRetryPolicy, pushRetryPolicy, routeGiveUpAfter
	routeRetryPolicy = backoff.Policy{Base: time.Millisecond, Max: 4 * time.Millisecond}
	pushRetryPolicy = backoff.Policy{Base: time.Millisecond, Max: 4 * time.Millisecond}
	routeGiveUpAfter = giveUpForTest
	t.Cleanup(func() { routeRetryPolicy, pushRetryPolicy, routeGiveUpAfter = oRetry, oPush, oGive })
}

type consumerRig struct {
	c      *Consumer
	rd     *recReader
	w      *world
	f      *fleet
	cancel context.CancelFunc
	done   chan struct{}
}

func startRouted(t *testing.T, w *world, f *fleet, pk durable.Parker, pol durable.ParkPolicy, msgs ...kafka.Message) *consumerRig {
	t.Helper()
	fastEverything(t)
	ctx, cancel := context.WithCancel(context.Background())
	rd := newRecReader(msgs...)
	c := &Consumer{reader: rd, router: New(w, f, quietLog()).WithAsyncPush(ctx), log: quietLog(), park: pol}
	if pk != nil {
		c.parker = pk
	}
	r := &consumerRig{c: c, rd: rd, w: w, f: f, cancel: cancel, done: make(chan struct{})}
	go func() { c.Run(ctx); close(r.done) }()
	t.Cleanup(r.stop)
	return r
}

func (r *consumerRig) stop() {
	r.cancel()
	select {
	case <-r.done:
	case <-time.After(5 * time.Second):
		panic("consumer did not stop")
	}
}

// ── tests ────────────────────────────────────────────────────────────────────

func TestRouted_RefusedRecipientIsParked_AndThePartitionMovesOn(t *testing.T) {
	w, f, pk := newWorld(), newFleet(), &memParker{}
	w.set(func() { w.reject["bad"] = true })
	before := testutil.ToFloat64(metrics.FanoutParkedRecipientsTotal.WithLabelValues(durable.ReasonRejected))
	r := startRouted(t, w, f, pk, fastPark,
		msgAt(1, chEvent("e1", "bad", "alice", "bob")),
		msgAt(2, chEvent("e2", "alice")),
		msgAt(3, chEvent("e3", "bob")))

	waitFor(t, "all three committed", func() bool { return r.rd.last() == 3 })
	if got := fmt.Sprint(r.rd.committed()); got != "[1 2 3]" {
		t.Fatalf("commits %s: must follow the log, one each, in order", got)
	}
	if got := pk.parked(); len(got) != 1 || got[0] != "bad" {
		t.Fatalf("parked %v, want exactly [bad]", got)
	}
	if w.has("alice") != 2 || w.has("bob") != 2 || w.has("bad") != 0 {
		t.Fatalf("outbox: alice=%d bob=%d bad=%d", w.has("alice"), w.has("bob"), w.has("bad"))
	}
	// The healthy recipients of the very event that held a bad one were routed live.
	waitFor(t, "live pushes", func() bool { return len(f.received("http://node-1")) >= 4 })
	if testutil.ToFloat64(metrics.FanoutParkedRecipientsTotal.WithLabelValues(durable.ReasonRejected))-before != 1 {
		t.Fatal("parked-recipient metric not incremented")
	}
}

func TestRouted_ParkFailureHoldsTheOffset_ThenRecovers(t *testing.T) {
	w, f, pk := newWorld(), newFleet(), &memParker{}
	w.set(func() { w.reject["bad"] = true })
	pk.setFail(errors.New("kafka: unknown topic"))
	r := startRouted(t, w, f, pk, fastPark, msgAt(1, chEvent("e1", "bad", "alice")), msgAt(2, chEvent("e2", "alice")))

	failures := testutil.ToFloat64(metrics.FanoutParkFailuresTotal)
	waitFor(t, "park attempts fail", func() bool { return testutil.ToFloat64(metrics.FanoutParkFailuresTotal) > failures+2 })
	if got := r.rd.committed(); len(got) != 0 {
		t.Fatalf("committed %v with the owed write neither in Redis nor parked", got)
	}
	if metrics.RouteStuckSeconds() <= 0 {
		t.Fatal("the stuck gauge must report the blocked record")
	}
	pk.setFail(nil)
	waitFor(t, "recovered", func() bool { return r.rd.last() == 2 })
	if got := pk.parked(); len(got) != 1 || got[0] != "bad" {
		t.Fatalf("parked %v", got)
	}
}

// A general outage is waited out: nothing is parked however long it lasts, nothing
// is committed, and when Redis returns everything is written and routed.
func TestRouted_GeneralOutage_ParksNothingAndLosesNothing(t *testing.T) {
	w, f, pk := newWorld(), newFleet(), &memParker{}
	w.set(func() { w.down = true })
	r := startRouted(t, w, f, pk, fastPark, msgAt(1, chEvent("e1", "alice", "bob")), msgAt(2, chEvent("e2", "alice")))

	time.Sleep(4 * fastPark.After)
	if len(pk.parked()) != 0 {
		t.Fatalf("parked %v during a general outage", pk.parked())
	}
	if got := r.rd.committed(); len(got) != 0 {
		t.Fatalf("committed %v during the outage", got)
	}
	if metrics.RouteStuckSeconds() < (3 * fastPark.After).Seconds() {
		t.Fatal("ws_route_stuck_seconds does not show the blocked record's age")
	}

	w.set(func() { w.down = false })
	waitFor(t, "drained after recovery", func() bool { return r.rd.last() == 2 })
	if w.has("alice") != 2 || w.has("bob") != 1 {
		t.Fatalf("lost writes: alice=%d bob=%d", w.has("alice"), w.has("bob"))
	}
	waitFor(t, "routed after recovery", func() bool { return len(f.received("http://node-1")) == 3 })
	if metrics.RouteStuckSeconds() != 0 {
		t.Fatal("stuck gauge did not clear once the consumer was unblocked")
	}
}

// A recipient that is unavailable (a dead shard) is parked only after the age
// bound, and only because Redis is taking other recipients' writes.
func TestRouted_UnavailableRecipient_ParkedAfterTheTimeoutWhileOthersAreServed(t *testing.T) {
	w, f, pk := newWorld(), newFleet(), &memParker{}
	w.set(func() { w.unavail["shardmate"] = true })
	r := startRouted(t, w, f, pk, fastPark, msgAt(1, chEvent("e1", "shardmate", "alice")))

	time.Sleep(fastPark.After / 3)
	if len(pk.parked()) != 0 {
		t.Fatal("parked before the timeout")
	}
	waitFor(t, "parked and committed", func() bool { return r.rd.last() == 1 })
	if got := pk.parked(); len(got) != 1 || got[0] != "shardmate" {
		t.Fatalf("parked %v", got)
	}
	if pk.recs[0].Reason != durable.ReasonTimeout {
		t.Fatalf("reason %q", pk.recs[0].Reason)
	}
}

// Only the failed recipients are retried: the ones that landed on the first
// attempt are not written again.
func TestRouted_PartialBatchFailure_RetriesOnlyWhatFailed(t *testing.T) {
	w, f := newWorld(), newFleet()
	w.set(func() { w.unavail["u3"] = true })
	r := startRouted(t, w, f, nil, durable.ParkPolicy{}, msgAt(1, chEvent("e1", "u1", "u2", "u3", "u4")))

	waitFor(t, "retrying", func() bool { return w.batchCount() >= 4 })
	if w.has("u1") != 1 || w.has("u2") != 1 || w.has("u4") != 1 {
		t.Fatal("the recipients that could be written were not")
	}
	w.mu.Lock()
	first, retry := w.batches[0], w.batches[len(w.batches)-1]
	w.mu.Unlock()
	if len(first) != 4 {
		t.Fatalf("first attempt wrote %v", first)
	}
	if len(retry) != 1 || retry[0] != "u3" {
		t.Fatalf("retry wrote %v, want only [u3]", retry)
	}
	if len(r.rd.committed()) != 0 {
		t.Fatal("committed with u3 still owed")
	}
	w.set(func() { w.unavail["u3"] = false })
	waitFor(t, "completes", func() bool { return r.rd.last() == 1 })
	if w.has("u3") != 1 {
		t.Fatal("u3 never written")
	}
}

// The lookup is retried while it can recover, and abandoned (counted) when it
// does not: the event is durable either way, and the partition moves on.
func TestRouted_LookupFailure_RecoversBeforeGiveUp_OrIsAbandonedAfter(t *testing.T) {
	// A wide window so a stalled CI machine cannot turn "recovers in time" into
	// "abandoned"; the abandonment half just waits it out.
	oldGive := giveUpForTest
	giveUpForTest = 1500 * time.Millisecond
	t.Cleanup(func() { giveUpForTest = oldGive })
	w, f := newWorld(), newFleet()
	w.set(func() { w.lookupDown = true })
	abandoned := testutil.ToFloat64(metrics.RouteAbandonedTotal)
	r := startRouted(t, w, f, nil, durable.ParkPolicy{},
		msgAt(1, chEvent("e1", "alice")), msgAt(2, chEvent("e2", "bob")))

	time.Sleep(100 * time.Millisecond)
	if len(r.rd.committed()) != 0 {
		t.Fatal("committed while the lookup could still recover")
	}
	w.set(func() { w.lookupDown = false }) // recovers inside the window
	waitFor(t, "both committed", func() bool { return r.rd.last() == 2 })
	waitFor(t, "live pushes after recovery", func() bool { return len(f.received("http://node-1")) == 2 })
	if testutil.ToFloat64(metrics.RouteAbandonedTotal) != abandoned {
		t.Fatal("abandoned although the lookup recovered in time")
	}

	// Now a lookup that never recovers.
	w.set(func() { w.lookupDown = true })
	r.rd.feed <- msgAt(3, chEvent("e3", "carol"))
	waitFor(t, "abandoned and committed", func() bool { return r.rd.last() == 3 })
	if testutil.ToFloat64(metrics.RouteAbandonedTotal)-abandoned != 1 {
		t.Fatal("abandonment not counted")
	}
	if w.has("carol") != 1 {
		t.Fatal("an abandoned live push must still have a durable replay copy")
	}
}

// A node that fails a few times is retried and then delivered; a node that is
// down costs its own users the live push (the outbox has it) and nobody else's.
func TestRouted_NodeOutage_IsolatedAndRetried(t *testing.T) {
	w, f := newWorld(), newFleet()
	w.set(func() {
		w.nodeOf = func(u string) string {
			if u == "onA" {
				return "node-a"
			}
			if u == "onFlaky" {
				return "node-flaky"
			}
			return "node-b"
		}
	})
	f.mu.Lock()
	f.dead["http://node-a"] = true
	f.failFirst["http://node-flaky"] = 2
	f.mu.Unlock()
	retries := testutil.ToFloat64(metrics.PushRetriesTotal)

	r := startRouted(t, w, f, nil, durable.ParkPolicy{},
		msgAt(1, chEvent("e1", "onA", "onB", "onFlaky")),
		msgAt(2, chEvent("e2", "onB")))
	waitFor(t, "committed", func() bool { return r.rd.last() == 2 })

	waitFor(t, "node-b gets both", func() bool { return fmt.Sprint(f.received("http://node-b")) == "[onB onB]" })
	waitFor(t, "flaky node delivered after retries", func() bool { return fmt.Sprint(f.received("http://node-flaky")) == "[onFlaky]" })
	waitFor(t, "dead node tried a bounded number of times", func() bool { return f.tries("http://node-a") == pushAttempts })
	if got := f.received("http://node-a"); len(got) != 0 {
		t.Fatalf("a dead node received %v", got)
	}
	// Recoverable: the dead node's user has the event in their outbox.
	if w.has("onA") != 1 {
		t.Fatal("the user on the dead node has no replay copy")
	}
	if testutil.ToFloat64(metrics.PushRetriesTotal)-retries < 4 { // 2 for flaky + 2 for dead
		t.Fatalf("retries counted: %v", testutil.ToFloat64(metrics.PushRetriesTotal)-retries)
	}
}

func TestPush_RefusalsAreNotRetried(t *testing.T) {
	w, f := newWorld(), newFleet()
	f.mu.Lock()
	f.refuse["http://node-1"] = true
	f.mu.Unlock()
	r := startRouted(t, w, f, nil, durable.ParkPolicy{}, msgAt(1, chEvent("e1", "alice")))
	waitFor(t, "committed", func() bool { return r.rd.last() == 1 })
	waitFor(t, "one attempt", func() bool { return f.tries("http://node-1") >= 1 })
	time.Sleep(50 * time.Millisecond)
	if f.tries("http://node-1") != 1 {
		t.Fatalf("a 403 was retried %d times", f.tries("http://node-1"))
	}
}

// A crash during an outage commits nothing; the restarted consumer re-reads and
// finishes the same records, and the duplicate work (a second push, a repeated
// ZADD) is harmless.
func TestRouted_Restart_ReprocessesUncommittedRecords_Idempotently(t *testing.T) {
	w, f := newWorld(), newFleet()
	w.set(func() { w.down = true })
	msgs := []kafka.Message{msgAt(1, chEvent("e1", "alice")), msgAt(2, chEvent("e2", "alice"))}
	r1 := startRouted(t, w, f, nil, durable.ParkPolicy{}, msgs...)
	waitFor(t, "retrying", func() bool { return w.batchCount() >= 3 })
	r1.stop()
	if got := r1.rd.committed(); len(got) != 0 {
		t.Fatalf("a stopped consumer committed %v", got)
	}

	w.set(func() { w.down = false })
	r2 := startRouted(t, w, f, nil, durable.ParkPolicy{}, msgs...)
	waitFor(t, "second incarnation commits", func() bool { return r2.rd.last() == 2 })
	if w.has("alice") != 2 {
		t.Fatalf("alice has %d events, want 2", w.has("alice"))
	}

	// The broker redelivers them yet again (the commit was lost): same result.
	r3 := startRouted(t, w, f, nil, durable.ParkPolicy{}, msgs...)
	waitFor(t, "third pass commits", func() bool { return r3.rd.last() == 2 })
	if w.has("alice") != 2 {
		t.Fatalf("duplicate processing changed the outbox: %d", w.has("alice"))
	}
	waitFor(t, "pushes are at-least-once", func() bool { return len(f.received("http://node-1")) >= 4 })
}

func TestRouted_OffsetsAreContiguousAndNeverBeyondUnfinishedWork(t *testing.T) {
	w, f, pk := newWorld(), newFleet(), &memParker{}
	w.set(func() { w.reject["bad"] = true })
	r := startRouted(t, w, f, pk, fastPark,
		msgAt(10, []byte(`{not json`)),
		msgAt(11, chEvent("e1", "alice")),
		msgAt(12, []byte(`{"type":"some.internal.event"}`)),
		msgAt(13, chEvent("e2", "bad")),
		msgAt(14, chEvent("e3", "bob")))
	waitFor(t, "all committed", func() bool { return r.rd.last() == 14 })
	if got := fmt.Sprint(r.rd.committed()); got != "[10 11 12 13 14]" {
		t.Fatalf("commits %s", got)
	}
}

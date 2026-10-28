package fanout

import (
	"context"
	"errors"
	"fmt"
	"sort"
	"sync"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus/testutil"

	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/metrics"
)

// Parking: the bounded end of a retry that cannot succeed. These pin that an
// owed write is only ever given up on by making it durable somewhere else, that
// one recipient cannot hold up unrelated ones, and that nothing is committed
// before its data is recoverable.

// partialErr is the error shape the real store returns: it names the users that
// did not land.
type partialErr struct{ failed, rejected []string }

func (e *partialErr) Error() string           { return fmt.Sprintf("partial: %v", e.failed) }
func (e *partialErr) FailedUsers() []string   { return e.failed }
func (e *partialErr) RejectedUsers() []string { return e.rejected }

// partialStore writes the users it can and reports the rest, as a Redis pipeline
// does. rejectFor users get a server-refusal; unavailFor users fail like a dead
// shard; down fails everyone with an opaque error.
type partialStore struct {
	*fakeStore
	pmu        sync.Mutex
	rejectFor  map[string]bool
	unavailFor map[string]bool
	allDown    bool
}

func newPartialStore() *partialStore {
	return &partialStore{fakeStore: newFakeStore(), rejectFor: map[string]bool{}, unavailFor: map[string]bool{}}
}

func (p *partialStore) set(f func()) { p.pmu.Lock(); f(); p.pmu.Unlock() }

func (p *partialStore) AppendOutboxMulti(ctx context.Context, users []string, score int64, raw []byte) error {
	p.pmu.Lock()
	var ok, failed, rejected []string
	down := p.allDown
	for _, u := range users {
		switch {
		case p.rejectFor[u]:
			failed, rejected = append(failed, u), append(rejected, u)
		case p.unavailFor[u]:
			failed = append(failed, u)
		default:
			ok = append(ok, u)
		}
	}
	p.pmu.Unlock()
	if down {
		return errRedis
	}
	if len(ok) > 0 {
		if err := p.fakeStore.AppendOutboxMulti(ctx, ok, score, raw); err != nil {
			return err
		}
	}
	if len(failed) > 0 {
		return &partialErr{failed: failed, rejected: rejected}
	}
	return nil
}

// memParker is an in-memory parked topic.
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
func (m *memParker) records() []durable.Record {
	m.mu.Lock()
	defer m.mu.Unlock()
	return append([]durable.Record(nil), m.recs...)
}
func (m *memParker) recipients() []string {
	var out []string
	for _, r := range m.records() {
		out = append(out, r.Recipients...)
	}
	sort.Strings(out)
	return out
}

var fastPark = durable.ParkPolicy{RejectedAttempts: 3, After: 150 * time.Millisecond}

func startWith(t *testing.T, st outboxStore, pk durable.Parker, pol durable.ParkPolicy) *rig {
	t.Helper()
	fastRetries(t)
	r := &rig{reader: newFakeReader(), hub: hub.New(), done: make(chan struct{})}
	r.c = newConsumer(r.reader, st, r.hub, quietLog())
	if pk != nil {
		r.c.WithParker(pk, pol)
	}
	ctx, cancel := context.WithCancel(context.Background())
	r.cancel = cancel
	go func() { defer close(r.done); r.c.Run(ctx) }()
	t.Cleanup(r.stop)
	return r
}

func parked(reason string) float64 {
	return testutil.ToFloat64(metrics.FanoutParkedRecipientsTotal.WithLabelValues(reason))
}

// The headline case: one recipient Redis refuses outright is parked after a few
// attempts, the offset moves past it, and the unrelated recipients of the same
// events — and of later ones — were durable all along.
func TestRejectedRecipient_IsParkedAndTheWatermarkAdvances(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.rejectFor["bad"] = true })
	pk := &memParker{}
	r := startWith(t, st, pk, fastPark)
	before := parked(durable.ReasonRejected)

	r.reader.feed <- msg(0, 1, event("e1", "bad", "alice", "bob"))
	for i := int64(2); i <= 5; i++ {
		r.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "alice"))
	}

	waitFor(t, "offset passes the parked record", func() bool { return r.reader.committedOffset(0) == 5 })
	if got := pk.recipients(); len(got) != 1 || got[0] != "bad" {
		t.Fatalf("parked %v, want exactly [bad]", got)
	}
	rec := pk.records()[0]
	if rec.Reason != durable.ReasonRejected || rec.EventID != "e1" || rec.Offset != 1 || len(rec.Outbox) == 0 || rec.Attempts < 1 {
		t.Fatalf("parked record is missing provenance or payload: %+v", rec)
	}
	if st.durableCount("alice") != 5 || st.durableCount("bob") != 1 {
		t.Fatalf("unrelated recipients are not durable: alice=%d bob=%d", st.durableCount("alice"), st.durableCount("bob"))
	}
	if st.durableCount("bad") != 0 {
		t.Fatal("the refused recipient cannot have been written")
	}
	if n, _ := r.c.queue.Stats(); n != 0 {
		t.Fatalf("backlog = %d after parking, want 0", n)
	}
	if parked(durable.ReasonRejected)-before != 1 {
		t.Fatal("parked-recipients metric not incremented")
	}
	r.reader.commitsAreMonotonic(t)
}

// While the parked topic itself cannot take the record, the write stays owed and
// the offset stays held. Nothing is committed on the strength of a park that did
// not happen.
func TestParkFailure_KeepsTheWriteOwedAndTheOffsetHeld(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.rejectFor["bad"] = true })
	pk := &memParker{}
	pk.setFail(errors.New("kafka: unknown topic"))
	r := startWith(t, st, pk, fastPark)
	failures := testutil.ToFloat64(metrics.FanoutParkFailuresTotal)

	r.reader.feed <- msg(0, 1, event("e1", "bad", "alice"))
	r.reader.feed <- msg(0, 2, event("e2", "alice"))
	waitFor(t, "park attempts fail", func() bool { return testutil.ToFloat64(metrics.FanoutParkFailuresTotal) > failures+2 })
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("committed %d although the owed write is neither in Redis nor parked", got)
	}
	if n, _ := r.c.queue.Stats(); n != 1 {
		t.Fatalf("backlog = %d, want the 1 owed event", n)
	}

	pk.setFail(nil) // the topic comes back
	waitFor(t, "parked once the topic recovers", func() bool { return r.reader.committedOffset(0) == 2 })
	if got := pk.recipients(); len(got) != 1 || got[0] != "bad" {
		t.Fatalf("parked %v, want [bad]", got)
	}
}

// A general Redis outage is not a reason to park anything — the source records
// are still in Kafka. However long it lasts (longer than the park timeout here),
// nothing is parked or committed; when Redis returns everything is written.
func TestProlongedOutage_ParksNothingAndRecoversWithoutLoss(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.allDown = true })
	pk := &memParker{}
	r := startWith(t, st, pk, fastPark)
	u := r.connect("alice")

	for i := int64(1); i <= 6; i++ {
		r.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "alice", "bob"))
	}
	waitFor(t, "live delivery continues", func() bool { return received(u) == 6 })
	time.Sleep(4 * fastPark.After) // well past the park timeout
	if recs := pk.records(); len(recs) != 0 {
		t.Fatalf("parked %d records during a general outage", len(recs))
	}
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("committed %d during the outage", got)
	}

	st.set(func() { st.allDown = false })
	waitFor(t, "everything committed after recovery", func() bool { return r.reader.committedOffset(0) == 6 })
	if st.durableCount("alice") != 6 || st.durableCount("bob") != 6 {
		t.Fatalf("lost writes: alice=%d bob=%d", st.durableCount("alice"), st.durableCount("bob"))
	}
	if len(pk.records()) != 0 {
		t.Fatal("recovered writes must not be parked")
	}
}

// A recipient that is unavailable (a dead Redis shard) rather than refused is
// parked only after the timeout, and only because Redis is demonstrably serving
// everyone else.
func TestUnavailableRecipient_ParkedOnlyAfterTheTimeoutWhileOthersAreServed(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.unavailFor["shardmate"] = true })
	pk := &memParker{}
	r := startWith(t, st, pk, fastPark)
	before := parked(durable.ReasonTimeout)

	r.reader.feed <- msg(0, 1, event("e1", "shardmate", "alice"))
	time.Sleep(fastPark.After / 3)
	if len(pk.records()) != 0 {
		t.Fatal("parked before the timeout: an unavailable recipient is not a rejected one")
	}
	waitFor(t, "parked after the timeout", func() bool { return r.reader.committedOffset(0) == 1 })
	recs := pk.records()
	if len(recs) != 1 || recs[0].Reason != durable.ReasonTimeout || len(recs[0].Recipients) != 1 || recs[0].Recipients[0] != "shardmate" {
		t.Fatalf("parked %+v", recs)
	}
	if st.durableCount("alice") != 1 {
		t.Fatal("alice's copy must be durable")
	}
	if parked(durable.ReasonTimeout)-before != 1 {
		t.Fatal("timeout reason not counted")
	}
}

// One stuck event no longer holds back the replay copies of the events behind it
// in the retry queue (head-of-line blocking in the old single ordered persister).
func TestStuckEvent_DoesNotDelayUnrelatedDeferredEvents(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.allDown = true; st.rejectFor["bad"] = true })
	r := startWith(t, st, nil, durable.ParkPolicy{}) // no parker: the stuck one stays stuck

	r.reader.feed <- msg(0, 1, event("stuck", "bad"))
	for i := int64(2); i <= 4; i++ {
		r.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "alice"))
	}
	waitFor(t, "all four deferred", func() bool { n, _ := r.c.queue.Stats(); return n == 4 })
	st.set(func() { st.allDown = false }) // Redis returns; "bad" is still refused

	waitFor(t, "unrelated events become durable", func() bool { return st.durableCount("alice") == 3 })
	waitFor(t, "backlog is just the stuck event", func() bool { n, _ := r.c.queue.Stats(); return n == 1 })
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("committed %d past the stuck record", got)
	}
}

// A crash during an outage commits nothing; the restarted consumer re-reads the
// same records and finishes them. A parked write that is processed again is parked
// again (a duplicate record), which a redrive absorbs.
func TestRestart_ReplaysUncommittedRecordsAndDuplicateParksAreHarmless(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.allDown = true })
	pk := &memParker{}
	r1 := startWith(t, st, pk, fastPark)
	for i := int64(1); i <= 3; i++ {
		r1.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "alice"))
	}
	waitFor(t, "deferred", func() bool { n, _ := r1.c.queue.Stats(); return n == 3 })
	r1.stop()
	if got := r1.reader.committedOffset(0); got != -1 {
		t.Fatalf("a crashed consumer committed %d", got)
	}

	// Restart: Redis is back; the broker redelivers from the committed offset.
	st.set(func() { st.allDown = false; st.rejectFor["bad"] = true })
	r2 := startWith(t, st, pk, fastPark)
	for i := int64(1); i <= 3; i++ {
		r2.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "alice", "bad"))
	}
	waitFor(t, "restarted consumer commits", func() bool { return r2.reader.committedOffset(0) == 3 })
	if st.durableCount("alice") != 3 {
		t.Fatalf("alice has %d entries after restart, want exactly 3", st.durableCount("alice"))
	}

	// The same records are delivered a third time (e.g. the commit was lost).
	r3 := startWith(t, st, pk, fastPark)
	for i := int64(1); i <= 3; i++ {
		r3.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "alice", "bad"))
	}
	waitFor(t, "duplicate processing commits again", func() bool { return r3.reader.committedOffset(0) == 3 })
	if got := len(pk.records()); got != 6 {
		t.Fatalf("parked records = %d, want 6 (3 events × 2 deliveries)", got)
	}
}

// Many events, a mix of healthy and refused recipients, several partitions: the
// commit point of each partition ends at its last record and never moves back.
func TestWatermark_AdvancesPerPartitionWithMixedFailures(t *testing.T) {
	st := newPartialStore()
	st.set(func() { st.rejectFor["bad"] = true })
	pk := &memParker{}
	r := startWith(t, st, pk, fastPark)

	for p := 0; p < 3; p++ {
		for i := int64(0); i < 20; i++ {
			rcpt := []string{"alice"}
			if i%4 == 0 {
				rcpt = append(rcpt, "bad")
			}
			r.reader.feed <- msg(p, i, event(fmt.Sprintf("p%d-%d", p, i), rcpt...))
		}
	}
	for p := 0; p < 3; p++ {
		waitFor(t, "partition committed", func() bool { return r.reader.committedOffset(p) == 19 })
	}
	r.reader.commitsAreMonotonic(t)
	if got := len(pk.recipients()); got != 15 { // 5 per partition
		t.Fatalf("parked %d recipient writes, want 15", got)
	}
	if st.durableCount("alice") != 60 {
		t.Fatalf("alice has %d, want 60", st.durableCount("alice"))
	}
}

// Redis dies in the middle of an event: the first chunk (500 recipients) landed,
// the second did not and now nothing can be written. The earlier success is not
// evidence that Redis is up, so nothing may be parked however old the event gets.
func TestOutageMidEvent_EarlierChunkSuccessDoesNotLicenseParking(t *testing.T) {
	old := healthyWindow
	healthyWindow = 30 * time.Millisecond
	t.Cleanup(func() { healthyWindow = old })

	st := newPartialStore()
	users := make([]string, 0, 600)
	for i := 0; i < 600; i++ {
		users = append(users, fmt.Sprintf("u%03d", i))
	}
	st.set(func() {
		for _, u := range users[500:] {
			st.unavailFor[u] = true // the second chunk fails, the first lands
		}
	})
	pk := &memParker{}
	r := startWith(t, st, pk, fastPark)
	r.reader.feed <- msg(0, 1, event("big", users...))
	waitFor(t, "first chunk landed", func() bool { return st.durableCount("u000") == 1 })

	st.set(func() { st.allDown = true }) // now Redis is down entirely
	time.Sleep(5 * fastPark.After)       // far past the park timeout and the healthy window
	if got := pk.recipients(); len(got) != 0 {
		t.Fatalf("parked %d recipients during a general outage", len(got))
	}
	if r.reader.committedOffset(0) != -1 {
		t.Fatal("committed with writes still owed")
	}
}

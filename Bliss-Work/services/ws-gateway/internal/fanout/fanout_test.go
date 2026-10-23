package fanout

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/segmentio/kafka-go"

	"github.com/prometheus/client_golang/prometheus/testutil"
	"github.com/task-board/shared-backoff"

	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/metrics"
)

func testRetries() float64 { return testutil.ToFloat64(metrics.FanoutRetriesTotal) }

// Broadcast-mode fan-out used to block the whole stream behind a replay-outbox
// write that could not complete, and before that committed the offset anyway.
// These tests pin the contract that replaced both:
//
//   - live delivery never waits for Redis;
//   - an offset is committed only when its record AND every earlier record of its
//     partition are durable, whatever order they finish in;
//   - an outage is retried automatically, stays visible, and loses nothing;
//   - nothing here claims exactly-once: a re-read record is re-pushed and
//     re-written, which the clients and the idempotent write absorb.

var errRedis = errors.New("redis: connection refused")

// ── fakes ────────────────────────────────────────────────────────────────────

// fakeStore is a replay outbox with a switchable outage. durable[user] holds the
// event ids that were written successfully.
type fakeStore struct {
	mu      sync.Mutex
	down    bool
	failFor map[string]bool // users whose writes always fail, even when !down
	// gate holds writes that include a given user until its channel is closed.
	gate map[string]chan struct{}
	// delayFor adds latency to writes that include a given user.
	delayFor map[string]time.Duration
	// inflight/maxInflight track concurrent AppendOutboxMulti calls.
	inflight, maxInflight int
	delay                 time.Duration
	calls                 int
	chunks                []int
	durable               map[string][]string
	block                 chan struct{} // when non-nil, writes wait for it to be closed
}

func newFakeStore() *fakeStore {
	return &fakeStore{durable: map[string][]string{}, failFor: map[string]bool{}, gate: map[string]chan struct{}{}, delayFor: map[string]time.Duration{}}
}

func (f *fakeStore) AppendOutboxMulti(ctx context.Context, users []string, _ int64, raw []byte) error {
	f.mu.Lock()
	f.calls++
	f.chunks = append(f.chunks, len(users))
	f.inflight++
	if f.inflight > f.maxInflight {
		f.maxInflight = f.inflight
	}
	defer func() { f.mu.Lock(); f.inflight--; f.mu.Unlock() }()
	down, delay, block := f.down, f.delay, f.block
	for _, u := range users {
		delay += f.delayFor[u]
	}
	bad := false
	var gates []chan struct{}
	for _, u := range users {
		bad = bad || f.failFor[u]
		if g := f.gate[u]; g != nil {
			gates = append(gates, g)
		}
	}
	f.mu.Unlock()

	for _, g := range gates {
		select {
		case <-g:
		case <-ctx.Done():
			return ctx.Err()
		}
	}

	if block != nil {
		select {
		case <-block:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	if delay > 0 {
		select {
		case <-time.After(delay):
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	if down || bad {
		return errRedis
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	for _, u := range users {
		f.durable[u] = append(f.durable[u], string(raw))
	}
	return nil
}

func (f *fakeStore) setDown(v bool) { f.mu.Lock(); f.down = v; f.mu.Unlock() }

func (f *fakeStore) durableCount(user string) int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return len(f.durable[user])
}

func (f *fakeStore) callCount() int { f.mu.Lock(); defer f.mu.Unlock(); return f.calls }

// fakeReader serves fed messages and records commits.
type fakeReader struct {
	feed    chan kafka.Message
	mu      sync.Mutex
	commits []kafka.Message
	fetched atomic.Int64
}

func newFakeReader() *fakeReader { return &fakeReader{feed: make(chan kafka.Message, 4096)} }

func (r *fakeReader) FetchMessage(ctx context.Context) (kafka.Message, error) {
	select {
	case m := <-r.feed:
		r.fetched.Add(1)
		return m, nil
	case <-ctx.Done():
		return kafka.Message{}, ctx.Err()
	}
}

func (r *fakeReader) CommitMessages(_ context.Context, msgs ...kafka.Message) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.commits = append(r.commits, msgs...)
	return nil
}

func (r *fakeReader) Close() error { return nil }

// committedOffset is the highest committed offset of a partition, -1 if none.
func (r *fakeReader) committedOffset(partition int) int64 {
	r.mu.Lock()
	defer r.mu.Unlock()
	high := int64(-1)
	for _, m := range r.commits {
		if m.Partition == partition && m.Offset > high {
			high = m.Offset
		}
	}
	return high
}

// commitsAreMonotonic fails the test if any partition's commit point moved back.
func (r *fakeReader) commitsAreMonotonic(t *testing.T) {
	t.Helper()
	r.mu.Lock()
	defer r.mu.Unlock()
	last := map[int]int64{}
	for _, m := range r.commits {
		if prev, ok := last[m.Partition]; ok && m.Offset < prev {
			t.Fatalf("partition %d commit went backwards: %d after %d", m.Partition, m.Offset, prev)
		}
		last[m.Partition] = m.Offset
	}
}

func quietLog() *slog.Logger { return slog.New(slog.NewTextHandler(io.Discard, nil)) }

// event builds a channel message addressed to members.
func event(id string, members ...string) []byte {
	quoted := ""
	for i, m := range members {
		if i > 0 {
			quoted += ","
		}
		quoted += fmt.Sprintf("%q", m)
	}
	return []byte(fmt.Sprintf(
		`{"type":"channel.message.created","eventId":%q,"occurredAt":"2026-10-23T09:00:00Z","members":[%s]}`, id, quoted))
}

func msg(partition int, offset int64, value []byte) kafka.Message {
	return kafka.Message{Topic: "t", Partition: partition, Offset: offset, Value: value, Time: time.Now()}
}

type rig struct {
	c      *Consumer
	reader *fakeReader
	store  *fakeStore
	hub    *hub.Hub
	cancel context.CancelFunc
	done   chan struct{}
}

func fastRetries(t *testing.T) {
	t.Helper()
	oldOuter, oldInner, oldBudget := fanoutRetryPolicy, outboxWriteRetryPolicy, inlinePersistBudget
	fanoutRetryPolicy = backoff.Policy{Base: time.Millisecond, Max: 5 * time.Millisecond}
	outboxWriteRetryPolicy = backoff.Policy{Base: time.Millisecond, Max: 2 * time.Millisecond}
	inlinePersistBudget = 300 * time.Millisecond
	t.Cleanup(func() { fanoutRetryPolicy, outboxWriteRetryPolicy, inlinePersistBudget = oldOuter, oldInner, oldBudget })
}

// start runs a consumer against fakes; stop is registered as cleanup.
func start(t *testing.T) *rig {
	t.Helper()
	fastRetries(t)
	r := &rig{reader: newFakeReader(), store: newFakeStore(), hub: hub.New(), done: make(chan struct{})}
	r.c = newConsumer(r.reader, r.store, r.hub, quietLog())
	ctx, cancel := context.WithCancel(context.Background())
	r.cancel = cancel
	go func() { defer close(r.done); r.c.Run(ctx) }()
	t.Cleanup(r.stop)
	return r
}

func (r *rig) stop() {
	r.cancel()
	select {
	case <-r.done:
	case <-time.After(5 * time.Second):
		panic("consumer did not stop")
	}
}

func (r *rig) connect(user string) *hub.Conn {
	c := hub.NewConn(user, "conn-"+user, "")
	r.hub.Add(c, 0, 0)
	return c
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(2 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", what)
}

func received(c *hub.Conn) int { return len(c.Send) }

// ── healthy path ─────────────────────────────────────────────────────────────

func TestHealthyPath_PushesLiveWritesTheOutboxThenCommits(t *testing.T) {
	r := start(t)
	bob := r.connect("bob")
	r.reader.feed <- msg(0, 10, event("e1", "bob", "alice"))

	waitFor(t, "commit", func() bool { return r.reader.committedOffset(0) == 10 })
	if received(bob) != 1 {
		t.Fatalf("bob received %d live pushes, want 1", received(bob))
	}
	if r.store.durableCount("bob") != 1 || r.store.durableCount("alice") != 1 {
		t.Fatal("every recipient, connected or not, must have a durable outbox entry")
	}
	if n, _ := r.c.queue.Stats(); n != 0 {
		t.Fatalf("backlog = %d, want 0", n)
	}
}

func TestLargeAudienceIsWrittenInPipelinedChunks(t *testing.T) {
	r := start(t)
	members := make([]string, 1200)
	for i := range members {
		members[i] = fmt.Sprintf("u%04d", i)
	}
	r.reader.feed <- msg(0, 1, event("big", members...))
	waitFor(t, "commit", func() bool { return r.reader.committedOffset(0) == 1 })

	r.store.mu.Lock()
	defer r.store.mu.Unlock()
	got := append([]int(nil), r.store.chunks...)
	sort.Ints(got) // chunks are written concurrently, so arrival order is not fixed
	if fmt.Sprint(got) != "[200 500 500]" {
		t.Fatalf("outbox writes = %v, want three pipelined chunks of 500, 500 and 200, not one call per recipient", r.store.chunks)
	}
}

func TestPermanentSkipsCommitWithoutTouchingRedis(t *testing.T) {
	r := start(t)
	r.reader.feed <- msg(0, 1, []byte(`{not json`))
	r.reader.feed <- msg(0, 2, []byte(`{"type":"some.internal.event"}`))
	waitFor(t, "commit", func() bool { return r.reader.committedOffset(0) == 2 })
	if r.store.callCount() != 0 {
		t.Fatal("an undeliverable record must not cost a Redis write")
	}
}

// ── live delivery is independent of Redis ────────────────────────────────────

func TestLiveDeliveryDoesNotWaitForTheOutboxWrite(t *testing.T) {
	r := start(t)
	release := make(chan struct{})
	r.store.mu.Lock()
	r.store.block = release // every write hangs until released
	r.store.mu.Unlock()
	bob := r.connect("bob")

	r.reader.feed <- msg(0, 1, event("e1", "bob"))
	waitFor(t, "live push while the write is still blocked", func() bool { return received(bob) == 1 })
	if r.reader.committedOffset(0) != -1 {
		t.Fatal("committed before the outbox write completed")
	}
	close(release)
	waitFor(t, "commit after the write", func() bool { return r.reader.committedOffset(0) == 1 })
}

func TestRedisOutage_LiveDeliveryContinuesForUnrelatedEvents_AndNothingCommitsUntilDurable(t *testing.T) {
	r := start(t)
	r.store.setDown(true)
	users := []string{"u1", "u2", "u3", "u4", "u5"}
	conns := map[string]*hub.Conn{}
	for _, u := range users {
		conns[u] = r.connect(u)
	}
	for i, u := range users {
		r.reader.feed <- msg(0, int64(i+1), event(fmt.Sprintf("e%d", i), u))
	}

	// Every later, unrelated event still reaches its socket promptly.
	waitFor(t, "all five live pushes during the outage", func() bool {
		for _, u := range users {
			if received(conns[u]) != 1 {
				return false
			}
		}
		return true
	})
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("committed offset %d during an outage; nothing is durable yet", got)
	}
	waitFor(t, "backlog visible", func() bool { n, _ := r.c.queue.Stats(); return n == 5 })
	if _, oldest := r.c.queue.Stats(); oldest <= 0 {
		t.Fatal("oldest-age must be reported while events wait")
	}

	// Redis returns: everything is persisted, in order, and the commit point
	// reaches the last record.
	r.store.setDown(false)
	waitFor(t, "recovery commit", func() bool { return r.reader.committedOffset(0) == 5 })
	for _, u := range users {
		if r.store.durableCount(u) != 1 {
			t.Fatalf("%s has %d durable entries after recovery, want 1", u, r.store.durableCount(u))
		}
	}
	waitFor(t, "backlog drained", func() bool { n, _ := r.c.queue.Stats(); return n == 0 })
	if r.c.storeDown.Load() {
		t.Fatal("outage flag must clear after the first successful write")
	}
	r.reader.commitsAreMonotonic(t)
}

func TestSlowRedis_IsDeferredAfterTheBudget_AndDoesNotDelayTheNextEvent(t *testing.T) {
	r := start(t)
	r.store.mu.Lock()
	r.store.delay = 2 * time.Second // far beyond the inline budget
	r.store.mu.Unlock()
	a, b := r.connect("a"), r.connect("b")

	r.reader.feed <- msg(0, 1, event("e1", "a"))
	r.reader.feed <- msg(0, 2, event("e2", "b"))
	// Both arrive long before either write could finish.
	waitFor(t, "both live pushes inside the slow write", func() bool { return received(a) == 1 && received(b) == 1 })
	if r.reader.committedOffset(0) != -1 {
		t.Fatal("committed with the writes still pending")
	}
	r.store.mu.Lock()
	r.store.delay = 0
	r.store.mu.Unlock()
	waitFor(t, "eventual durability and commit", func() bool { return r.reader.committedOffset(0) == 2 })
}

// ── commit ordering ──────────────────────────────────────────────────────────

// A record finishing inline while an earlier one is still being persisted is the
// case the watermark exists for: it is durable, but committing it would tell the
// broker the earlier one is too.
func TestOffsetNeverPassesAnIncompleteEarlierRecord(t *testing.T) {
	r := start(t)
	gate := make(chan struct{})
	r.store.mu.Lock()
	r.store.gate["slow"] = gate
	r.store.mu.Unlock()

	// An outage defers records 1 and 2; when Redis returns the persister finishes 1
	// (clearing the outage flag) and then sits on 2, whose write is gated.
	r.store.setDown(true)
	r.reader.feed <- msg(0, 1, event("e1", "first"))
	r.reader.feed <- msg(0, 2, event("e2", "slow"))
	waitFor(t, "both deferred", func() bool { n, _ := r.c.queue.Stats(); return n == 2 })
	r.store.setDown(false)
	waitFor(t, "record 1 committed", func() bool { return r.reader.committedOffset(0) == 1 })

	// Record 3 now takes the inline path and is durable immediately.
	r.reader.feed <- msg(0, 3, event("e3", "third"))
	waitFor(t, "record 3 durable", func() bool { return r.store.durableCount("third") == 1 })
	time.Sleep(50 * time.Millisecond)
	if got := r.reader.committedOffset(0); got != 1 {
		t.Fatalf("commit point = %d; it must stay at 1 while record 2 is not durable (3 is)", got)
	}

	close(gate)
	waitFor(t, "release", func() bool { return r.reader.committedOffset(0) == 3 })
	r.reader.commitsAreMonotonic(t)
}

func TestPartitionsCommitIndependently(t *testing.T) {
	r := start(t)
	gate := make(chan struct{})
	r.store.mu.Lock()
	r.store.gate["slow"] = gate
	r.store.mu.Unlock()

	// Same set-up as above: the persister ends up blocked on partition 0's record 2
	// with the outage flag already cleared.
	r.store.setDown(true)
	r.reader.feed <- msg(0, 1, event("e1", "first"))
	r.reader.feed <- msg(0, 2, event("e2", "slow"))
	waitFor(t, "both deferred", func() bool { n, _ := r.c.queue.Stats(); return n == 2 })
	r.store.setDown(false)
	waitFor(t, "record 1 committed", func() bool { return r.reader.committedOffset(0) == 1 })

	// A record on a DIFFERENT partition is committable at once.
	r.reader.feed <- msg(1, 1, event("p1", "other"))
	waitFor(t, "partition 1 commits independently", func() bool { return r.reader.committedOffset(1) == 1 })
	if got := r.reader.committedOffset(0); got != 1 {
		t.Fatalf("partition 0 commit = %d, want it held at 1", got)
	}
	close(gate)
	waitFor(t, "partition 0 released", func() bool { return r.reader.committedOffset(0) == 2 })
}

// With no parker configured (the Phase 2/3 behaviour), a recipient whose write can
// never succeed still holds the commit point back — but it no longer holds back
// the replay-outbox writes of unrelated events, and live delivery carries on. The
// backlog, its age and the retry counter all report it. Nothing is dropped.
// (With a parker the event is eventually parked; see park_test.go.)
func TestPermanentlyUnwritableRecipient_StaysVisible_LiveContinues(t *testing.T) {
	r := start(t)
	r.store.failFor["bad"] = true
	good := r.connect("good")
	before := testRetries()

	r.reader.feed <- msg(0, 1, event("e1", "bad"))
	for i := int64(2); i <= 5; i++ {
		r.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "good"))
	}
	waitFor(t, "later events still delivered live", func() bool { return received(good) == 4 })
	waitFor(t, "retries counted", func() bool { return testRetries() > before+2 })
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("committed %d past a record that is not durable", got)
	}
	// The four good events were written by the pool and are durable; only the
	// event that cannot be written is owed, and it is reported.
	waitFor(t, "later events durable", func() bool { return r.store.durableCount("good") == 4 })
	n, oldest := r.c.queue.Stats()
	if n != 1 || oldest <= 0 {
		t.Fatalf("backlog=%d oldest=%v; the one stuck event must be reported", n, oldest)
	}
}

// ── back-pressure and shutdown ───────────────────────────────────────────────

func TestBackPressure_StopsFetchingWhenTooManyRecordsAreUncommittable(t *testing.T) {
	old := maxOutstandingRecords
	maxOutstandingRecords = 3
	t.Cleanup(func() { maxOutstandingRecords = old })

	r := start(t)
	r.store.setDown(true)
	for i := int64(1); i <= 10; i++ {
		r.reader.feed <- msg(0, i, event(fmt.Sprintf("e%d", i), "u"))
	}
	waitFor(t, "limit reached", func() bool { return r.reader.fetched.Load() >= 3 })
	time.Sleep(60 * time.Millisecond)
	if got := r.reader.fetched.Load(); got != 3 {
		t.Fatalf("fetched %d records with the bound at 3; the log is being consumed without limit", got)
	}

	r.store.setDown(false)
	waitFor(t, "all drained after recovery", func() bool { return r.reader.committedOffset(0) == 10 })
}

func TestShutdownDuringOutage_CommitsNothingAndStopsPromptly(t *testing.T) {
	r := start(t)
	r.store.setDown(true)
	r.reader.feed <- msg(0, 1, event("e1", "u"))
	waitFor(t, "deferred", func() bool { n, _ := r.c.queue.Stats(); return n == 1 })

	r.cancel()
	select {
	case <-r.done:
	case <-time.After(2 * time.Second):
		t.Fatal("Run did not stop promptly on cancellation")
	}
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("shutdown committed %d for an event that was never durable", got)
	}
}

// ── duplicates and recovery re-push ──────────────────────────────────────────

func TestRedeliveredRecordIsHarmless(t *testing.T) {
	r := start(t)
	bob := r.connect("bob")
	r.reader.feed <- msg(0, 5, event("same", "bob"))
	r.reader.feed <- msg(0, 5, event("same", "bob")) // Kafka re-read after a rebalance or restart
	waitFor(t, "both processed", func() bool { return r.store.durableCount("bob") == 2 })
	waitFor(t, "commit", func() bool { return r.reader.committedOffset(0) == 5 })

	// The write is the same member twice (idempotent in Redis) and the client
	// receives the same eventId twice, which it dedupes. No claim of exactly-once.
	if received(bob) != 2 {
		t.Fatalf("live pushes = %d; a re-read is delivered again by design", received(bob))
	}
	r.reader.commitsAreMonotonic(t)
}

func TestRecoveryRepushesToRecipientsWhoConnectedDuringTheOutage(t *testing.T) {
	r := start(t)
	r.store.setDown(true)
	early := r.connect("early") // connected when the event arrived
	r.reader.feed <- msg(0, 1, event("e1", "early", "late"))
	waitFor(t, "deferred", func() bool { n, _ := r.c.queue.Stats(); return n == 1 })
	if received(early) != 1 {
		t.Fatal("connected recipient must be pushed immediately")
	}

	late := r.connect("late") // connects while the write is still owed
	if received(late) != 0 {
		t.Fatal("late connector has nothing yet")
	}
	r.store.setDown(false)
	waitFor(t, "late recipient receives it after the write lands", func() bool { return received(late) == 1 })
	waitFor(t, "commit", func() bool { return r.reader.committedOffset(0) == 1 })
	if received(early) != 1 {
		t.Fatalf("early recipient got %d copies; the re-push must target only those who had no socket", received(early))
	}
}

// ── concurrency ──────────────────────────────────────────────────────────────

// Many events, several partitions, a Redis that flaps throughout: everything ends
// up durable, the commit point reaches the end of every partition, and it never
// moves backwards. Run with -race.
func TestFlappingRedis_ConcurrentProcessingEndsConsistent(t *testing.T) {
	r := start(t)
	var stopFlap atomic.Bool
	go func() {
		for !stopFlap.Load() {
			r.store.setDown(true)
			time.Sleep(7 * time.Millisecond)
			r.store.setDown(false)
			time.Sleep(11 * time.Millisecond)
		}
	}()

	const perPartition, partitions = 150, 4
	for p := 0; p < partitions; p++ {
		for i := 1; i <= perPartition; i++ {
			r.reader.feed <- msg(p, int64(i), event(fmt.Sprintf("p%d-%d", p, i), fmt.Sprintf("user-%d", p)))
		}
	}
	time.Sleep(150 * time.Millisecond)
	stopFlap.Store(true)
	r.store.setDown(false)

	waitFor(t, "every partition fully committed", func() bool {
		for p := 0; p < partitions; p++ {
			if r.reader.committedOffset(p) != perPartition {
				return false
			}
		}
		return true
	})
	for p := 0; p < partitions; p++ {
		u := fmt.Sprintf("user-%d", p)
		r.store.mu.Lock()
		got := append([]string(nil), r.store.durable[u]...)
		r.store.mu.Unlock()
		seen := map[string]bool{}
		for _, g := range got {
			seen[g] = true
		}
		if len(seen) != perPartition {
			t.Fatalf("%s: %d distinct events durable, want %d (nothing may be lost)", u, len(seen), perPartition)
		}
	}
	r.reader.commitsAreMonotonic(t)
	waitFor(t, "queue empty", func() bool { n, _ := r.c.queue.Stats(); return n == 0 })
}

func TestOutboxWritesAreResumedPerChunkNotRepeated(t *testing.T) {
	// Chunks that succeeded while another failed must not be rewritten on the
	// retry (keeps a recovering Redis from re-absorbing the whole audience).
	st := newFakeStore()
	c := newConsumer(newFakeReader(), st, hub.New(), quietLog())
	members := make([]string, 1100)
	for i := range members {
		members[i] = fmt.Sprintf("u%d", i)
	}
	st.failFor["u1050"] = true // lives in the third chunk
	p, ok := c.prepare(event("big", members...))
	if !ok {
		t.Fatal("prepare failed")
	}
	if err := c.persist(context.Background(), &p, false); err == nil {
		t.Fatal("expected the third chunk to fail")
	}
	if len(p.pending) != 1 || len(p.pending[0]) != 100 {
		t.Fatalf("pending = %d chunks; want just the failed chunk of 100", len(p.pending))
	}
	delete(st.failFor, "u1050")
	if err := c.persist(context.Background(), &p, false); err != nil || len(p.pending) != 0 {
		t.Fatalf("retry: pending=%d err=%v", len(p.pending), err)
	}
	st.mu.Lock()
	defer st.mu.Unlock()
	if len(st.durable["u0"]) != 1 {
		t.Fatalf("u0 written %d times; the retry must repeat only the failed chunk", len(st.durable["u0"]))
	}
}

// ── pipelined persistence (F-12) ─────────────────────────────────────────────

// Events' outbox writes overlap instead of queueing behind one another, so a
// Redis round trip no longer caps throughput or delays the next event.
func TestWrites_OverlapAcrossEvents(t *testing.T) {
	r := start(t)
	r.store.mu.Lock()
	r.store.delay = 20 * time.Millisecond // a slow-ish Redis round trip
	r.store.mu.Unlock()

	const n = 160
	began := time.Now()
	for i := 1; i <= n; i++ {
		r.reader.feed <- msg(0, int64(i), event(fmt.Sprintf("e%d", i), fmt.Sprintf("u%d", i)))
	}
	waitFor(t, "all committed", func() bool { return r.reader.committedOffset(0) == n })
	elapsed := time.Since(began)

	serial := n * 20 * time.Millisecond // what one write at a time would take
	if elapsed > serial/3 {
		t.Fatalf("%d events took %v with 20ms writes; serial would be %v — writes are not overlapping", n, elapsed, serial)
	}
	r.store.mu.Lock()
	peak := r.store.maxInflight
	r.store.mu.Unlock()
	if peak < 2 {
		t.Fatalf("peak concurrent writes = %d", peak)
	}
	if peak > persistWorkers*chunkParallelism {
		t.Fatalf("peak concurrent writes = %d exceeds the bound %d", peak, persistWorkers*chunkParallelism)
	}
	r.reader.commitsAreMonotonic(t)
}

// Live push order is log order even when the writes finish in any order.
func TestLivePushOrderIsLogOrder_WhateverOrderTheWritesFinishIn(t *testing.T) {
	r := start(t)
	// Earlier events get SLOWER writes, so they finish last.
	for i := 1; i <= 20; i++ {
		r.store.mu.Lock()
		r.store.delayFor[fmt.Sprintf("slow%d", i)] = time.Duration(21-i) * 5 * time.Millisecond
		r.store.mu.Unlock()
	}
	bob := r.connect("bob")
	for i := 1; i <= 20; i++ {
		r.reader.feed <- msg(0, int64(i), event(fmt.Sprintf("ev-%02d", i), "bob", fmt.Sprintf("slow%d", i)))
	}
	waitFor(t, "all pushed", func() bool { return received(bob) == 20 })
	for i := 1; i <= 20; i++ {
		select {
		case raw := <-bob.Send:
			if want := fmt.Sprintf("ev-%02d", i); !strings.Contains(string(raw), want) {
				t.Fatalf("frame %d is %s, want %s: live order must equal log order", i, raw, want)
			}
		default:
			t.Fatal("missing frame")
		}
	}
	waitFor(t, "all committed", func() bool { return r.reader.committedOffset(0) == 20 })
	r.reader.commitsAreMonotonic(t)
}

func TestLargeAudienceChunksAreWrittenConcurrentlyButBounded(t *testing.T) {
	r := start(t)
	r.store.mu.Lock()
	r.store.delay = 15 * time.Millisecond
	r.store.mu.Unlock()
	members := make([]string, 10_000) // 20 chunks
	for i := range members {
		members[i] = fmt.Sprintf("m%05d", i)
	}
	began := time.Now()
	r.reader.feed <- msg(0, 1, event("big", members...))
	waitFor(t, "committed", func() bool { return r.reader.committedOffset(0) == 1 })
	_ = began
	r.store.mu.Lock()
	defer r.store.mu.Unlock()
	if r.store.maxInflight < 2 {
		t.Fatalf("chunks of one large event were written one at a time (peak concurrency %d)", r.store.maxInflight)
	}
	if r.store.maxInflight > chunkParallelism {
		t.Fatalf("%d chunks in flight for one event, bound is %d", r.store.maxInflight, chunkParallelism)
	}
}

// One recipient whose write can never succeed must not keep a whole chunk of
// unrelated users out of the replay outbox: the failed chunk is bisected until
// only the bad recipient is owed.
func TestOneBadRecipientDoesNotKeepItsChunkOutOfTheOutbox(t *testing.T) {
	r := start(t)
	members := make([]string, 400) // a single chunk
	for i := range members {
		members[i] = fmt.Sprintf("m%03d", i)
	}
	bad := "m237"
	r.store.failFor[bad] = true
	// Another chunk's success is what tells the persister the store is healthy,
	// so give the event a second chunk.
	more := make([]string, 600)
	for i := range more {
		more[i] = fmt.Sprintf("n%03d", i)
	}
	r.reader.feed <- msg(0, 1, event("e1", append(append([]string{}, members...), more...)...))

	waitFor(t, "every good recipient durable", func() bool {
		total := 0
		r.store.mu.Lock()
		for u := range r.store.durable {
			total++
			_ = u
		}
		r.store.mu.Unlock()
		return total == 999
	})
	if r.store.durableCount(bad) != 0 {
		t.Fatal("the bad recipient cannot be durable")
	}
	if got := r.reader.committedOffset(0); got != -1 {
		t.Fatalf("committed %d with one recipient still owed", got)
	}
	n, _ := r.c.queue.Stats()
	if n != 1 {
		t.Fatalf("backlog = %d, want the single event", n)
	}
	r.store.mu.Lock()
	delete(r.store.failFor, bad)
	r.store.mu.Unlock()
	waitFor(t, "released", func() bool { return r.reader.committedOffset(0) == 1 })
}

func TestBisectionIsNotUsedDuringAnOutage(t *testing.T) {
	st := newFakeStore()
	st.down = true
	c := newConsumer(newFakeReader(), st, hub.New(), quietLog())
	members := make([]string, 400)
	for i := range members {
		members[i] = fmt.Sprintf("m%03d", i)
	}
	p, _ := c.prepare(event("e", members...))
	for i := 0; i < 5; i++ {
		_ = c.persist(context.Background(), &p, true)
	}
	if len(p.pending) != 1 || len(p.pending[0]) != 400 {
		t.Fatalf("pending = %d chunks; with nothing succeeding the chunk must stay whole (no request amplification)", len(p.pending))
	}
	if st.callCount() != 5 {
		t.Fatalf("store saw %d calls over 5 attempts", st.callCount())
	}
}

// BenchmarkPersistPipeline measures how fast the consume loop clears events when
// each outbox write takes 2 ms: "serial" is one writer with no queue — the consume
// loop waits for each write, as it did before writes were overlapped — and
// "pooled" is the shipped configuration.
func BenchmarkPersistPipeline(b *testing.B) {
	for _, mode := range []string{"serial", "pooled"} {
		b.Run(mode, func(b *testing.B) {
			oldWorkers := persistWorkers
			defer func() { persistWorkers = oldWorkers }()
			st := newFakeStore()
			st.delay = 2 * time.Millisecond
			rd := newFakeReader()
			if mode == "serial" {
				persistWorkers = 1
			}
			c := newConsumer(rd, st, hub.New(), quietLog())
			if mode == "serial" {
				c.inline = make(chan *inlineJob) // no queue: hand-off waits for the single writer
			}
			ctx, cancel := context.WithCancel(context.Background())
			done := make(chan struct{})
			go func() { defer close(done); c.Run(ctx) }()
			b.ResetTimer()
			for i := 1; i <= b.N; i++ {
				rd.feed <- msg(0, int64(i), event(fmt.Sprintf("e%d", i), "u"))
			}
			for rd.committedOffset(0) != int64(b.N) {
				time.Sleep(time.Millisecond)
			}
			b.StopTimer()
			cancel()
			<-done
		})
	}
}

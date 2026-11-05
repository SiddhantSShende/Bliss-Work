package router

import (
	"context"
	"fmt"
	"io"
	"log/slog"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus/testutil"

	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/push"
)

// The routed path's isolated fixes: chunked/parallel outbox writes and pushes that
// do not hold the consumer. (How it differs from broadcast mode, and what is left
// alone, is in docs/architecture/WEBSOCKET_ARCHITECTURE.md §1.9.)

func quietLog() *slog.Logger { return slog.New(slog.NewTextHandler(io.Discard, nil)) }

// recordingStore counts outbox calls and their concurrency; nodes are per-user.
type recordingStore struct {
	fakeStore
	cmu        sync.Mutex
	chunkSizes []int
	inflight   int
	maxInfl    int
	failChunk  func(users []string) bool
	delay      time.Duration
	nodeOf     func(user string) string
	forgotten  []string
}

func (s *recordingStore) AppendOutboxMulti(_ context.Context, users []string, _ int64, _ []byte) error {
	s.cmu.Lock()
	s.chunkSizes = append(s.chunkSizes, len(users))
	s.inflight++
	if s.inflight > s.maxInfl {
		s.maxInfl = s.inflight
	}
	fail := s.failChunk != nil && s.failChunk(users)
	delay := s.delay
	s.cmu.Unlock()
	time.Sleep(delay)
	s.cmu.Lock()
	s.inflight--
	s.cmu.Unlock()
	if fail {
		return errRedis
	}
	return nil
}

func (s *recordingStore) NodesForUsers(_ context.Context, users []string) (map[string][]string, error) {
	m := map[string][]string{}
	for _, u := range users {
		n := "node-1"
		if s.nodeOf != nil {
			n = s.nodeOf(u)
		}
		m[u] = []string{n}
	}
	return m, nil
}

func (s *recordingStore) ForgetNodeAddr(id string) {
	s.cmu.Lock()
	s.forgotten = append(s.forgotten, id)
	s.cmu.Unlock()
}

func bigEvent(n int) []byte {
	var b strings.Builder
	for i := 0; i < n; i++ {
		if i > 0 {
			b.WriteString(",")
		}
		fmt.Fprintf(&b, `"m%05d"`, i)
	}
	return []byte(`{"type":"channel.message.created","eventId":"e","occurredAt":"2026-10-23T09:00:00Z","members":[` + b.String() + `]}`)
}

func TestRoute_LargeAudienceIsWrittenInBoundedParallelChunks(t *testing.T) {
	st := &recordingStore{delay: 5 * time.Millisecond}
	r := New(st, &fakePusher{}, quietLog())
	if err := r.Route(context.Background(), bigEvent(2300)); err != nil {
		t.Fatal(err)
	}
	st.cmu.Lock()
	defer st.cmu.Unlock()
	total := 0
	for _, n := range st.chunkSizes {
		total += n
		if n > outboxChunk {
			t.Fatalf("chunk of %d exceeds %d", n, outboxChunk)
		}
	}
	if total != 2300 || len(st.chunkSizes) != 5 {
		t.Fatalf("chunks %v (sum %d); want 5 chunks covering all 2300 recipients", st.chunkSizes, total)
	}
	if st.maxInfl < 2 || st.maxInfl > outboxParallel {
		t.Fatalf("peak concurrent chunk writes = %d, want within [2, %d]", st.maxInfl, outboxParallel)
	}
}

func TestRoute_OneFailingChunkFailsTheEvent_ButEveryChunkIsAttempted(t *testing.T) {
	st := &recordingStore{failChunk: func(u []string) bool { return u[0] == "m00500" }}
	p := &fakePusher{}
	err := New(st, p, quietLog()).Route(context.Background(), bigEvent(1500))
	if err == nil {
		t.Fatal("a failed chunk must fail the event so it is retried and not committed")
	}
	st.cmu.Lock()
	n := len(st.chunkSizes)
	st.cmu.Unlock()
	if n != 3 {
		t.Fatalf("%d chunks attempted, want all 3 (the others are idempotent progress)", n)
	}
	if p.pushes != 0 {
		t.Fatal("nothing may be pushed for an event that is not fully durable")
	}
}

// ── asynchronous push ────────────────────────────────────────────────────────

type blockingPusher struct {
	mu      sync.Mutex
	gate    map[string]chan struct{} // per-address gates
	sent    map[string][]int         // address → batch sizes in send order
	started chan string
	fail    map[string]bool
}

func newBlockingPusher() *blockingPusher {
	return &blockingPusher{gate: map[string]chan struct{}{}, sent: map[string][]int{}, started: make(chan string, 1024), fail: map[string]bool{}}
}

func (p *blockingPusher) Push(ctx context.Context, addr string, ds []push.Delivery) (push.Result, error) {
	p.started <- addr
	p.mu.Lock()
	g := p.gate[addr]
	failing := p.fail[addr]
	p.mu.Unlock()
	if g != nil {
		select {
		case <-g:
		case <-ctx.Done():
			return push.Result{}, ctx.Err()
		}
	}
	p.mu.Lock()
	p.sent[addr] = append(p.sent[addr], len(ds))
	p.mu.Unlock()
	if failing {
		return push.Result{}, errRedis
	}
	return push.Result{Accepted: len(ds)}, nil
}

func (p *blockingPusher) sentTo(addr string) []int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return append([]int(nil), p.sent[addr]...)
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

// Two events addressed to two nodes; node-a is stuck. The consumer's Route calls
// return immediately and node-b still receives everything.
func TestAsyncPush_ASlowNodeDoesNotHoldUpRoutingOrOtherNodes(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	st := &recordingStore{nodeOf: func(u string) string {
		if u == "alice" {
			return "node-a"
		}
		return "node-b"
	}}
	p := newBlockingPusher()
	p.gate["http://node-a"] = make(chan struct{}) // never released
	r := New(st, p, quietLog()).WithAsyncPush(ctx)

	ev := func(i int) []byte {
		return []byte(fmt.Sprintf(`{"type":"channel.message.created","eventId":"e%d","occurredAt":"2026-10-23T09:00:00Z","members":["alice","bob"]}`, i))
	}
	began := time.Now()
	for i := 0; i < 10; i++ {
		if err := r.Route(ctx, ev(i)); err != nil {
			t.Fatal(err)
		}
	}
	if d := time.Since(began); d > time.Second {
		t.Fatalf("10 Route calls took %v with one node stuck; pushes are blocking the consumer", d)
	}
	waitFor(t, "node-b to receive all 10", func() bool { return len(p.sentTo("http://node-b")) == 10 })
	if got := len(p.sentTo("http://node-a")); got != 0 {
		t.Fatalf("stuck node recorded %d sends", got)
	}
}

func TestAsyncPush_PreservesPerNodeOrder(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	st := &recordingStore{}
	p := newBlockingPusher()
	r := New(st, p, quietLog()).WithAsyncPush(ctx)
	for i := 1; i <= 50; i++ {
		// i members → batch size i identifies the event.
		var ids []string
		for j := 0; j < i; j++ {
			ids = append(ids, fmt.Sprintf(`"u%d"`, j))
		}
		raw := []byte(`{"type":"channel.message.created","eventId":"e","occurredAt":"2026-10-23T09:00:00Z","members":[` + strings.Join(ids, ",") + `]}`)
		if err := r.Route(ctx, raw); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, "all sent", func() bool { return len(p.sentTo("http://node-1")) == 50 })
	for i, n := range p.sentTo("http://node-1") {
		if n != i+1 {
			t.Fatalf("batch %d has %d deliveries; pushes to one node must go out in event order", i, n)
		}
	}
}

func TestAsyncPush_FullQueueShedsAndCounts_NeverBlocks(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	st := &recordingStore{}
	p := newBlockingPusher()
	p.gate["http://node-1"] = make(chan struct{})
	r := New(st, p, quietLog()).WithAsyncPush(ctx)
	before := testutil.ToFloat64(metrics.PushShedTotal)

	raw := []byte(`{"type":"channel.message.created","eventId":"e","occurredAt":"2026-10-23T09:00:00Z","members":["u1","u2","u3"]}`)
	began := time.Now()
	const events = nodeQueueDepth + 40
	for i := 0; i < events; i++ {
		if err := r.Route(ctx, raw); err != nil {
			t.Fatalf("Route must succeed even when pushes are shed: %v", err)
		}
	}
	if time.Since(began) > 2*time.Second {
		t.Fatal("Route blocked on a full push queue")
	}
	// One batch is held by the stuck worker, nodeQueueDepth wait; the rest are shed.
	shed := testutil.ToFloat64(metrics.PushShedTotal) - before
	if want := float64((events - nodeQueueDepth - 1) * 3); shed < want-3 || shed > want+3 {
		t.Fatalf("shed %v deliveries, want ≈%v", shed, want)
	}
}

func TestAsyncPush_FailedPushForgetsTheCachedAddress(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	st := &recordingStore{}
	p := newBlockingPusher()
	p.fail["http://node-1"] = true
	r := New(st, p, quietLog()).WithAsyncPush(ctx)
	_ = r.Route(ctx, []byte(`{"type":"channel.message.created","eventId":"e","occurredAt":"2026-10-23T09:00:00Z","members":["u1"]}`))
	waitFor(t, "address to be forgotten", func() bool {
		st.cmu.Lock()
		defer st.cmu.Unlock()
		return len(st.forgotten) == 1 && st.forgotten[0] == "node-1"
	})
}

func TestAsyncPush_ShutdownStopsWorkersAndRefusesNewWork(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	st := &recordingStore{}
	p := newBlockingPusher()
	p.gate["http://node-1"] = make(chan struct{})
	r := New(st, p, quietLog()).WithAsyncPush(ctx)
	raw := []byte(`{"type":"channel.message.created","eventId":"e","occurredAt":"2026-10-23T09:00:00Z","members":["u1"]}`)
	_ = r.Route(ctx, raw)
	<-p.started
	cancel()
	// A cancelled router sheds instead of queueing into the void.
	before := testutil.ToFloat64(metrics.PushShedTotal)
	if err := r.Route(context.Background(), raw); err != nil {
		t.Fatal(err)
	}
	if testutil.ToFloat64(metrics.PushShedTotal) <= before {
		t.Fatal("work after shutdown must be shed and counted, not queued")
	}
}

func TestAsyncPush_IdleWorkersRetireAndRespawnOnDemand(t *testing.T) {
	old := nodeWorkerIdle
	nodeWorkerIdle = 25 * time.Millisecond
	t.Cleanup(func() { nodeWorkerIdle = old })

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	st := &recordingStore{}
	p := newBlockingPusher()
	r := New(st, p, quietLog()).WithAsyncPush(ctx)
	raw := []byte(`{"type":"channel.message.created","eventId":"e","occurredAt":"2026-10-23T09:00:00Z","members":["u1"]}`)
	_ = r.Route(ctx, raw)
	waitFor(t, "first send", func() bool { return len(p.sentTo("http://node-1")) == 1 })
	workers := func() int { r.async.mu.Lock(); defer r.async.mu.Unlock(); return len(r.async.nodes) }
	waitFor(t, "the idle worker to retire", func() bool { return workers() == 0 })

	_ = r.Route(ctx, raw) // respawns on demand
	waitFor(t, "send after respawn", func() bool { return len(p.sentTo("http://node-1")) == 2 })

	// Enqueue racing retirement loses nothing it accepted. (Timer so short that
	// workers retire between nearly every burst.)
	var wg sync.WaitGroup
	var routed atomic.Int32
	for g := 0; g < 8; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for j := 0; j < 15; j++ {
				_ = r.Route(ctx, raw)
				routed.Add(1)
				time.Sleep(time.Duration(j%3) * 20 * time.Millisecond)
			}
		}()
	}
	wg.Wait()
	waitFor(t, "every accepted batch sent", func() bool { return len(p.sentTo("http://node-1")) == 2+int(routed.Load()) })
}

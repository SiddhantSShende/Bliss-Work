package presence

import (
	"context"
	"fmt"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

type recorder struct {
	mu      sync.Mutex
	batches []map[string]string // one entry per delivery, in order
	orgs    []string
	block   chan struct{} // when non-nil, deliver waits on it
}

func (r *recorder) deliver(ctx context.Context, org string, t map[string]string) {
	if r.block != nil {
		<-r.block
	}
	cp := make(map[string]string, len(t))
	for k, v := range t {
		cp[k] = v
	}
	r.mu.Lock()
	r.batches = append(r.batches, cp)
	r.orgs = append(r.orgs, org)
	r.mu.Unlock()
}

func (r *recorder) snapshot() []map[string]string {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]map[string]string(nil), r.batches...)
}

func waitUntil(t *testing.T, what string, cond func() bool) {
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

func TestBatcher_ManyTransitionsOneDelivery_LatestWins(t *testing.T) {
	r := &recorder{}
	b := newBatcher(30*time.Millisecond, r.deliver)
	ctx := context.Background()
	for i := 0; i < 100; i++ {
		b.add(ctx, "org", fmt.Sprintf("u%d", i), typeOnline)
	}
	// A flap inside the window collapses to its final state.
	b.add(ctx, "org", "flap", typeOnline)
	b.add(ctx, "org", "flap", typeOffline)
	b.add(ctx, "org", "flap", typeOnline)

	waitUntil(t, "delivery", func() bool { return len(r.snapshot()) >= 1 })
	time.Sleep(80 * time.Millisecond)
	got := r.snapshot()
	if len(got) != 1 {
		t.Fatalf("%d deliveries for one window, want exactly 1 (one read of the online set)", len(got))
	}
	if len(got[0]) != 101 || got[0]["flap"] != typeOnline {
		t.Fatalf("batch has %d users, flap=%q; want 101 and the final state", len(got[0]), got[0]["flap"])
	}
}

func TestBatcher_FlapEndingOfflineIsStillAnnouncedOffline(t *testing.T) {
	r := &recorder{}
	b := newBatcher(20*time.Millisecond, r.deliver)
	b.add(context.Background(), "org", "u", typeOnline)
	b.add(context.Background(), "org", "u", typeOffline)
	waitUntil(t, "delivery", func() bool { return len(r.snapshot()) == 1 })
	if r.snapshot()[0]["u"] != typeOffline {
		t.Fatal("the final state must always be sent — a recipient may have seen the earlier online")
	}
}

func TestBatcher_OrgsAreIndependent(t *testing.T) {
	r := &recorder{}
	b := newBatcher(20*time.Millisecond, r.deliver)
	b.add(context.Background(), "a", "u", typeOnline)
	b.add(context.Background(), "b", "u", typeOffline)
	waitUntil(t, "both orgs", func() bool { return len(r.snapshot()) == 2 })
}

// While one batch is being delivered, later transitions wait and go out in the
// NEXT batch — two deliveries for an org never overlap or overtake each other.
func TestBatcher_DeliveriesPerOrgAreSerialisedAndOrdered(t *testing.T) {
	r := &recorder{block: make(chan struct{})}
	var inFlight, maxInFlight atomic.Int32
	deliver := func(ctx context.Context, org string, tr map[string]string) {
		n := inFlight.Add(1)
		for {
			m := maxInFlight.Load()
			if n <= m || maxInFlight.CompareAndSwap(m, n) {
				break
			}
		}
		r.deliver(ctx, org, tr)
		inFlight.Add(-1)
	}
	b := newBatcher(10*time.Millisecond, deliver)
	ctx := context.Background()
	b.add(ctx, "org", "u", typeOnline)
	waitUntil(t, "first delivery to start", func() bool { return inFlight.Load() == 1 })

	// The first delivery is stuck; the user goes offline meanwhile, repeatedly
	// past several windows.
	for i := 0; i < 5; i++ {
		b.add(ctx, "org", "u", typeOffline)
		time.Sleep(15 * time.Millisecond)
	}
	if inFlight.Load() != 1 {
		t.Fatalf("a second delivery started while the first was in flight: %d", inFlight.Load())
	}
	close(r.block)
	waitUntil(t, "second delivery", func() bool { return len(r.snapshot()) == 2 })
	got := r.snapshot()
	if got[0]["u"] != typeOnline || got[1]["u"] != typeOffline {
		t.Fatalf("batches reordered: %v", got)
	}
	if maxInFlight.Load() != 1 {
		t.Fatalf("max concurrent deliveries for one org = %d", maxInFlight.Load())
	}
}

func TestBatcher_FullBatchIsFlushedWithoutWaitingOutTheWindow(t *testing.T) {
	r := &recorder{}
	b := newBatcher(time.Hour, r.deliver) // would never fire on its own
	for i := 0; i < maxPendingPerOrg; i++ {
		b.add(context.Background(), "org", fmt.Sprintf("u%d", i), typeOnline)
	}
	waitUntil(t, "size-triggered flush", func() bool { return len(r.snapshot()) == 1 })
	if len(r.snapshot()[0]) != maxPendingPerOrg {
		t.Fatal("wrong batch")
	}
}

func TestBatcher_StopDeliversPendingAndLaterAreImmediate(t *testing.T) {
	r := &recorder{}
	b := newBatcher(time.Hour, r.deliver)
	b.add(context.Background(), "a", "u1", typeOffline)
	b.add(context.Background(), "b", "u2", typeOffline)
	if len(r.snapshot()) != 0 {
		t.Fatal("nothing should be delivered before the window")
	}
	b.stop()
	if len(r.snapshot()) != 2 {
		t.Fatalf("stop delivered %d batches, want 2", len(r.snapshot()))
	}
	b.add(context.Background(), "a", "u3", typeOffline) // after stop: synchronous
	if len(r.snapshot()) != 3 {
		t.Fatal("transitions after stop must be delivered immediately")
	}
}

func TestBatcher_ZeroWindowIsTheOriginalImmediateBehaviour(t *testing.T) {
	r := &recorder{}
	b := newBatcher(0, r.deliver)
	b.add(context.Background(), "org", "u", typeOnline)
	if len(r.snapshot()) != 1 {
		t.Fatal("window 0 must deliver synchronously")
	}
}

func TestBatcher_IdleOrgsHoldNoState(t *testing.T) {
	r := &recorder{}
	b := newBatcher(5*time.Millisecond, r.deliver)
	for i := 0; i < 50; i++ {
		b.add(context.Background(), fmt.Sprintf("org-%d", i), "u", typeOnline)
	}
	waitUntil(t, "all delivered", func() bool { return len(r.snapshot()) == 50 })
	waitUntil(t, "state released", func() bool {
		b.mu.Lock()
		defer b.mu.Unlock()
		return len(b.orgs) == 0
	})
}

// Hammer from many goroutines under -race: every user's FINAL state is delivered,
// and no delivery for an org overlaps another.
func TestBatcher_ConcurrentTransitionsEndInTheFinalState(t *testing.T) {
	r := &recorder{}
	var running, overlap atomic.Int32
	deliver := func(ctx context.Context, org string, tr map[string]string) {
		if running.Add(1) > 1 {
			overlap.Add(1)
		}
		time.Sleep(time.Millisecond)
		r.deliver(ctx, org, tr)
		running.Add(-1)
	}
	b := newBatcher(3*time.Millisecond, deliver)
	var wg sync.WaitGroup
	for g := 0; g < 8; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			for i := 0; i < 200; i++ {
				typ := typeOnline
				if i%2 == 1 {
					typ = typeOffline
				}
				b.add(context.Background(), "org", fmt.Sprintf("user-%d", g), typ)
			}
		}(g)
	}
	wg.Wait()
	b.stop()
	last := map[string]string{}
	for _, batch := range r.snapshot() {
		for u, typ := range batch {
			last[u] = typ
		}
	}
	for g := 0; g < 8; g++ {
		if last[fmt.Sprintf("user-%d", g)] != typeOffline { // 200th add (i=199) is offline
			t.Fatalf("user-%d final state %q, want offline", g, last[fmt.Sprintf("user-%d", g)])
		}
	}
	if overlap.Load() != 0 {
		t.Fatalf("%d overlapping deliveries for one org", overlap.Load())
	}
}

// A delivery that panics must neither kill the process nor wedge the org: the
// next batch is delivered and stop() returns.
func TestBatcher_PanickingDeliveryDoesNotWedgeTheOrg(t *testing.T) {
	var calls atomic.Int32
	delivered := make(chan string, 4)
	b := newBatcher(10*time.Millisecond, func(_ context.Context, org string, tr map[string]string) {
		if calls.Add(1) == 1 {
			panic("boom")
		}
		for u := range tr {
			delivered <- u
		}
	})
	b.add(context.Background(), "org", "u1", "presence.online")
	time.Sleep(60 * time.Millisecond) // the panicking batch has run
	b.add(context.Background(), "org", "u2", "presence.online")
	select {
	case u := <-delivered:
		if u != "u2" {
			t.Fatalf("delivered %q", u)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("the org was wedged by the panicking delivery")
	}
	done := make(chan struct{})
	go func() { b.stop(); close(done) }()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("stop() hung after a panicking delivery")
	}
}

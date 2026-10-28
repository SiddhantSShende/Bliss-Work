package presence

import (
	"context"
	"errors"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

type fetcher struct {
	calls atomic.Int32
	gate  chan struct{}
	ids   []string
	err   error
}

func (f *fetcher) fetch(ctx context.Context, org string) ([]string, error) {
	f.calls.Add(1)
	if f.gate != nil {
		select {
		case <-f.gate:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	return f.ids, f.err
}

func TestSnapshotCache_ConcurrentHellosShareOneRead(t *testing.T) {
	f := &fetcher{gate: make(chan struct{}), ids: []string{"a", "b"}}
	c := newSnapshotCache(time.Second, f.fetch)
	var wg sync.WaitGroup
	results := make([][]string, 50)
	for i := range results {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			results[i], _ = c.get(context.Background(), "org")
		}(i)
	}
	waitUntil(t, "the read to start", func() bool { return f.calls.Load() == 1 })
	time.Sleep(30 * time.Millisecond) // let the other 49 queue up behind it
	close(f.gate)
	wg.Wait()
	if f.calls.Load() != 1 {
		t.Fatalf("%d Redis reads for 50 simultaneous hellos, want 1", f.calls.Load())
	}
	for i, r := range results {
		if len(r) != 2 {
			t.Fatalf("caller %d got %v", i, r)
		}
	}
}

func TestSnapshotCache_ReusesWithinTTLThenRefreshes(t *testing.T) {
	f := &fetcher{ids: []string{"a"}}
	c := newSnapshotCache(50*time.Millisecond, f.fetch)
	for i := 0; i < 5; i++ {
		if _, err := c.get(context.Background(), "org"); err != nil {
			t.Fatal(err)
		}
	}
	if f.calls.Load() != 1 {
		t.Fatalf("calls = %d within the TTL, want 1", f.calls.Load())
	}
	time.Sleep(70 * time.Millisecond)
	_, _ = c.get(context.Background(), "org")
	if f.calls.Load() != 2 {
		t.Fatalf("calls = %d after the TTL, want 2", f.calls.Load())
	}
}

func TestSnapshotCache_TransitionInvalidatesImmediately(t *testing.T) {
	f := &fetcher{ids: []string{"a"}}
	c := newSnapshotCache(time.Hour, f.fetch)
	_, _ = c.get(context.Background(), "org")
	c.invalidate("org")
	_, _ = c.get(context.Background(), "org")
	if f.calls.Load() != 2 {
		t.Fatalf("calls = %d; a transition must force the next hello to re-read", f.calls.Load())
	}
	// Other orgs are untouched.
	_, _ = c.get(context.Background(), "other")
	c.invalidate("org")
	_, _ = c.get(context.Background(), "other")
	if f.calls.Load() != 3 {
		t.Fatalf("calls = %d; invalidating org must not evict other", f.calls.Load())
	}
}

func TestSnapshotCache_ARead_StartedBeforeAnInvalidation_IsNotCached(t *testing.T) {
	f := &fetcher{gate: make(chan struct{}), ids: []string{"stale"}}
	c := newSnapshotCache(time.Hour, f.fetch)
	done := make(chan struct{})
	go func() { _, _ = c.get(context.Background(), "org"); close(done) }()
	waitUntil(t, "read in flight", func() bool { return f.calls.Load() == 1 })
	c.invalidate("org") // a transition lands while the read is in flight
	close(f.gate)
	<-done
	f.gate = nil
	_, _ = c.get(context.Background(), "org")
	if f.calls.Load() != 2 {
		t.Fatalf("calls = %d; the pre-transition read must not be served afterwards", f.calls.Load())
	}
}

func TestSnapshotCache_ErrorsAreNotCachedAndEveryWaiterRetries(t *testing.T) {
	f := &fetcher{err: errors.New("redis down")}
	c := newSnapshotCache(time.Hour, f.fetch)
	if _, err := c.get(context.Background(), "org"); err == nil {
		t.Fatal("expected the error")
	}
	f.err = nil
	f.ids = []string{"a"}
	ids, err := c.get(context.Background(), "org")
	if err != nil || len(ids) != 1 {
		t.Fatalf("after recovery: %v %v", ids, err)
	}
}

func TestSnapshotCache_WaiterHonoursItsOwnContext(t *testing.T) {
	f := &fetcher{gate: make(chan struct{}), ids: []string{"a"}}
	c := newSnapshotCache(time.Hour, f.fetch)
	go func() { _, _ = c.get(context.Background(), "org") }()
	waitUntil(t, "read in flight", func() bool { return f.calls.Load() == 1 })
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Millisecond)
	defer cancel()
	if _, err := c.get(ctx, "org"); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("got %v, want the waiter's own deadline", err)
	}
	close(f.gate)
}

func TestSnapshotCache_ZeroTTLReadsEveryTime(t *testing.T) {
	f := &fetcher{ids: []string{"a"}}
	c := newSnapshotCache(0, f.fetch)
	for i := 0; i < 3; i++ {
		_, _ = c.get(context.Background(), "org")
	}
	if f.calls.Load() != 3 {
		t.Fatalf("calls = %d, want 3 with caching off", f.calls.Load())
	}
}

func TestSnapshotCache_IsBounded(t *testing.T) {
	f := &fetcher{ids: []string{"a"}}
	c := newSnapshotCache(time.Hour, f.fetch)
	for i := 0; i < 3*maxSnapshotEntries; i++ {
		_, _ = c.get(context.Background(), string(rune('a'+i%26))+time.Duration(i).String())
	}
	c.mu.Lock()
	n := len(c.entries)
	c.mu.Unlock()
	if n > maxSnapshotEntries {
		t.Fatalf("cache grew to %d entries, bound %d", n, maxSnapshotEntries)
	}
}

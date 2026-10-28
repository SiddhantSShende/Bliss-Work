package durable

import (
	"context"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/segmentio/kafka-go"
	"github.com/task-board/shared-backoff"
)

func eventually(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", what)
}

func newRetrier(workers int, attempt func(context.Context, *Job[string]) bool, done func(*Job[string])) *Retrier[string] {
	return &Retrier[string]{
		Attempt: attempt, Done: done, Workers: workers,
		Policy:         backoff.Policy{Base: time.Millisecond, Max: 4 * time.Millisecond},
		AttemptTimeout: time.Second,
	}
}

func runRetrier(t *testing.T, r *Retrier[string]) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { defer close(done); r.Run(ctx) }()
	t.Cleanup(func() {
		cancel()
		select {
		case <-done:
		case <-time.After(2 * time.Second):
		}
	})
}

// A job that never succeeds does not hold up the others: each has its own due time.
func TestRetrier_AStuckJobDoesNotBlockOthers(t *testing.T) {
	var finished sync.Map
	r := newRetrier(2, func(_ context.Context, j *Job[string]) bool { return j.Data != "stuck" },
		func(j *Job[string]) { finished.Store(j.Data, true) })
	runRetrier(t, r)

	r.Add(&Job[string]{Data: "stuck"})
	for _, n := range []string{"a", "b", "c", "d", "e"} {
		r.Add(&Job[string]{Data: n})
	}
	eventually(t, "the others finish", func() bool {
		n := 0
		finished.Range(func(_, _ any) bool { n++; return true })
		return n == 5
	})
	if n, _ := r.Stats(); n != 1 {
		t.Fatalf("queued = %d, want only the stuck job", n)
	}
	if _, ok := finished.Load("stuck"); ok {
		t.Fatal("stuck job reported finished")
	}
}

// A failing job is retried on a backoff, not in a tight loop, and a job is never
// attempted by two workers at once.
func TestRetrier_BacksOffAndNeverRunsAJobConcurrently(t *testing.T) {
	var running, maxRunning, attempts atomic.Int32
	r := newRetrier(4, func(_ context.Context, _ *Job[string]) bool {
		n := running.Add(1)
		if n > maxRunning.Load() {
			maxRunning.Store(n)
		}
		time.Sleep(2 * time.Millisecond)
		running.Add(-1)
		return attempts.Add(1) >= 8
	}, nil)
	runRetrier(t, r)
	r.Add(&Job[string]{Data: "one"})
	eventually(t, "job completes", func() bool { n, _ := r.Stats(); return n == 0 })
	if maxRunning.Load() != 1 {
		t.Fatalf("one job was attempted by %d workers at once", maxRunning.Load())
	}
}

// Attempts are bounded by the worker count however many jobs are queued: an
// outage is probed, not stormed.
func TestRetrier_ConcurrencyIsBoundedByWorkers(t *testing.T) {
	var running, maxRunning atomic.Int32
	var finished atomic.Int32
	r := newRetrier(3, func(_ context.Context, _ *Job[string]) bool {
		n := running.Add(1)
		for {
			m := maxRunning.Load()
			if n <= m || maxRunning.CompareAndSwap(m, n) {
				break
			}
		}
		time.Sleep(3 * time.Millisecond)
		running.Add(-1)
		return true
	}, func(*Job[string]) { finished.Add(1) })
	runRetrier(t, r)
	for i := 0; i < 40; i++ {
		r.Add(&Job[string]{Data: "j"})
	}
	eventually(t, "all done", func() bool { return finished.Load() == 40 })
	if maxRunning.Load() > 3 {
		t.Fatalf("%d attempts in flight with 3 workers", maxRunning.Load())
	}
}

func TestRetrier_StopsOnCancelLeavingJobsQueued(t *testing.T) {
	r := newRetrier(2, func(context.Context, *Job[string]) bool { return false }, nil)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { defer close(done); r.Run(ctx) }()
	r.Add(&Job[string]{Data: "x"})
	time.Sleep(10 * time.Millisecond)
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("Run did not return after cancel")
	}
	if n, _ := r.Stats(); n != 1 {
		t.Fatalf("queued = %d; an unfinished job must stay (its offset is uncommitted)", n)
	}
}

func TestTracker_OutstandingCounts(t *testing.T) {
	tr := NewTracker()
	a := tr.Begin(kafka.Message{Topic: "t", Offset: 1})
	tr.Begin(kafka.Message{Topic: "t", Offset: 2})
	if tr.Outstanding() != 2 {
		t.Fatal("outstanding != 2")
	}
	tr.Finish(a)
	if tr.Outstanding() != 1 {
		t.Fatal("outstanding != 1")
	}
}

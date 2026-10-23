package durable

import (
	"context"
	"sort"
	"sync"
	"time"

	"github.com/task-board/shared-backoff"
)

// Job is one deferred unit of work: an event whose durable write did not complete
// inline. Data is the caller's state for it (what is still owed).
type Job[T any] struct {
	Entry    *Entry
	Data     T
	Enqueued time.Time
	Attempts int

	next time.Time
	busy bool
}

// Retrier re-attempts deferred jobs until they are done.
//
// The earlier design drained one FIFO, one event at a time, retrying the head
// until it succeeded. That made a single event whose write could never succeed
// the head of line for every deferred event behind it: their live push had
// happened, but their replay copies waited for the stuck one, and so did the
// commit watermark. Here every job carries its own due time, so a failing job
// backs off while the others go through, and a small fixed pool of workers
// attempts them — a few concurrent probes during an outage rather than a retry
// storm, and no more attempts in flight than workers however many jobs wait.
//
// Ordering of the WRITES is deliberately not preserved: each is an idempotent
// ZADD scored by occurredAt, so the order they land in is irrelevant. The order of
// COMMITS is, and the Tracker owns that.
type Retrier[T any] struct {
	// Attempt makes one try and reports whether the job is finished (durable, or
	// parked). It is called with at most one goroutine per job.
	Attempt func(ctx context.Context, j *Job[T]) (done bool)
	// Done runs once for each finished job, after it has left the queue.
	Done func(j *Job[T])

	Workers        int
	Policy         backoff.Policy
	AttemptTimeout time.Duration

	mu    sync.Mutex
	jobs  []*Job[T]
	wake  chan struct{}
	start sync.Once
}

func (r *Retrier[T]) init() { r.start.Do(func() { r.wake = make(chan struct{}, 1) }) }

// Add queues a job for its first re-attempt, due immediately.
func (r *Retrier[T]) Add(j *Job[T]) {
	r.init()
	j.Enqueued = time.Now()
	j.next = j.Enqueued
	r.mu.Lock()
	r.jobs = append(r.jobs, j)
	r.mu.Unlock()
	r.nudge()
}

func (r *Retrier[T]) nudge() {
	select {
	case r.wake <- struct{}{}:
	default:
	}
}

// Stats reports how many jobs are queued (including any being attempted) and the
// age of the oldest.
func (r *Retrier[T]) Stats() (int, time.Duration) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if len(r.jobs) == 0 {
		return 0, 0
	}
	oldest := r.jobs[0].Enqueued
	for _, j := range r.jobs[1:] {
		if j.Enqueued.Before(oldest) {
			oldest = j.Enqueued
		}
	}
	return len(r.jobs), time.Since(oldest)
}

// Snapshot returns the queued jobs oldest first, for tests and diagnostics. The
// jobs are live; callers must not mutate them.
func (r *Retrier[T]) Snapshot() []*Job[T] {
	r.mu.Lock()
	defer r.mu.Unlock()
	out := append([]*Job[T](nil), r.jobs...)
	sort.Slice(out, func(i, j int) bool { return out[i].Enqueued.Before(out[j].Enqueued) })
	return out
}

// take returns the due, idle job with the earliest due time, marking it busy; or
// the time to wait until the next job is due (zero when nothing is waiting).
func (r *Retrier[T]) take() (*Job[T], time.Duration) {
	r.mu.Lock()
	defer r.mu.Unlock()
	now := time.Now()
	var best *Job[T]
	var soonest time.Time
	due := 0
	for _, j := range r.jobs {
		if j.busy {
			continue
		}
		if !j.next.After(now) {
			due++
			if best == nil || j.next.Before(best.next) {
				best = j
			}
		} else if soonest.IsZero() || j.next.Before(soonest) {
			soonest = j.next
		}
	}
	if best != nil {
		best.busy = true
		if due > 1 {
			r.nudge() // chain the wake-up: another idle worker can take the next one
		}
		return best, 0
	}
	if soonest.IsZero() {
		return nil, 0
	}
	return nil, time.Until(soonest)
}

func (r *Retrier[T]) remove(j *Job[T]) {
	r.mu.Lock()
	for i, x := range r.jobs {
		if x == j {
			r.jobs[i] = r.jobs[len(r.jobs)-1]
			r.jobs[len(r.jobs)-1] = nil
			r.jobs = r.jobs[:len(r.jobs)-1]
			break
		}
	}
	r.mu.Unlock()
}

// Run starts the workers and blocks until ctx ends and they have stopped. A job
// still queued at that point is left alone: its record was never finished, so its
// offset was never committed and a restart re-reads it.
func (r *Retrier[T]) Run(ctx context.Context) {
	r.init()
	n := r.Workers
	if n < 1 {
		n = 1
	}
	var wg sync.WaitGroup
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			r.work(ctx)
		}()
	}
	wg.Wait()
}

func (r *Retrier[T]) work(ctx context.Context) {
	for {
		j, wait := r.take()
		if j == nil {
			var timer <-chan time.Time
			var t *time.Timer
			if wait > 0 {
				t = time.NewTimer(wait)
				timer = t.C
			}
			select {
			case <-ctx.Done():
				if t != nil {
					t.Stop()
				}
				return
			case <-r.wake:
			case <-timer:
			}
			if t != nil {
				t.Stop()
			}
			continue
		}
		j.Attempts++
		actx, cancel := context.WithTimeout(ctx, r.AttemptTimeout)
		done := r.Attempt(actx, j)
		cancel()
		if ctx.Err() != nil && !done {
			return
		}
		if done {
			r.remove(j)
			if r.Done != nil {
				r.Done(j)
			}
			// A finished job frees a worker for the next due one immediately.
			r.nudge()
			continue
		}
		r.mu.Lock()
		j.next = time.Now().Add(r.Policy.Delay(j.Attempts))
		j.busy = false
		r.mu.Unlock()
		// Workers parked with nothing due recompute their wait: this job is idle
		// again, and its due time may be the soonest.
		r.nudge()
	}
}

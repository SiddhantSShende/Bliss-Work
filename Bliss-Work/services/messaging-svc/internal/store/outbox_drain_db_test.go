package store

// Outbox publication behaviour against a real Postgres (same opt-in harness as
// outbox_reliability_db_test.go): row-level failures, concurrency between
// publisher replicas, prolonged failure and recovery, and the commit-time wake-up.

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/events"
)

// resetOutbox marks everything already queued as published so a test sees only
// its own rows (the database is shared across tests in the package).
func resetOutbox(t *testing.T, s *Store) {
	t.Helper()
	if _, err := s.pool.Exec(context.Background(),
		`UPDATE outbox SET published_at = now() WHERE published_at IS NULL AND dead_lettered_at IS NULL`); err != nil {
		t.Fatalf("reset outbox: %v", err)
	}
}

// seedOutbox inserts n rows, oldest first, and returns their ids in order.
func seedOutbox(t *testing.T, s *Store, n int) []string {
	t.Helper()
	ids := make([]string, n)
	base := time.Now().Add(-time.Hour)
	for i := range ids {
		ids[i] = uuid.Must(uuid.NewV7()).String()
		if _, err := s.pool.Exec(context.Background(),
			`INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES ($1, $2, $3, $4, $5)`,
			ids[i], events.TopicMessaging, fmt.Sprintf("k%d", i), []byte(fmt.Sprintf(`{"n":%d}`, i)),
			base.Add(time.Duration(i)*time.Millisecond)); err != nil {
			t.Fatalf("seed outbox: %v", err)
		}
	}
	return ids
}

func outboxState(t *testing.T, s *Store, id string) (published bool, attempts int, deferredUntilFuture bool, errText string) {
	t.Helper()
	var e *string
	if err := s.pool.QueryRow(context.Background(), `
		SELECT published_at IS NOT NULL, publish_attempts, COALESCE(next_attempt_at > now(), false), publish_error
		  FROM outbox WHERE id = $1`, id).Scan(&published, &attempts, &deferredUntilFuture, &e); err != nil {
		t.Fatalf("read row %s: %v", id, err)
	}
	if e != nil {
		errText = *e
	}
	return
}

var drainOpts = DrainOptions{MaxPayloadBytes: events.MaxPayloadBytes}

// One rejected row must not hold back the rows claimed with it, and its failure
// bookkeeping must survive (it lives in the same transaction as the locks).
func TestDrain_RowRejection_PublishesTheRestAndBacksOffTheBadRow(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 3)
	bad := ids[1]
	rejected := errors.New("kafka: topic not found")
	ctx := context.Background()

	drain := func() DrainStats {
		st, err := s.Drain(ctx, 10, drainOpts, func(rows []OutboxRow) PublishOutcome {
			out := PublishOutcome{}
			for _, r := range rows {
				if r.ID == bad {
					if out.Failed == nil {
						out.Failed = map[string]RowFailure{}
					}
					out.Failed[r.ID] = RowFailure{Err: rejected, Defer: true}
				}
			}
			return out
		})
		if err != nil {
			t.Fatalf("drain: %v", err)
		}
		return st
	}

	st := drain()
	if st.Published != 2 || st.Failed != 1 {
		t.Fatalf("first drain published=%d failed=%d, want 2 and 1", st.Published, st.Failed)
	}
	if len(st.PublishLatencies) != 2 {
		t.Fatalf("latencies = %d, want one per published row", len(st.PublishLatencies))
	}
	for _, id := range []string{ids[0], ids[2]} {
		if pub, _, _, _ := outboxState(t, s, id); !pub {
			t.Fatalf("healthy row %s was held back by the rejected row", id)
		}
	}
	pub, attempts, deferred, msg := outboxState(t, s, bad)
	if pub || attempts != 1 || deferred || msg != rejected.Error() {
		t.Fatalf("rejected row: published=%v attempts=%d deferred=%v err=%q; want unpublished, 1, not yet deferred, its error", pub, attempts, deferred, msg)
	}

	drain() // second rejection: still at the normal pace
	if _, attempts, deferred, _ = outboxState(t, s, bad); attempts != 2 || deferred {
		t.Fatalf("after 2 rejections attempts=%d deferred=%v; the first two keep the normal pace", attempts, deferred)
	}
	drain() // third: backoff begins
	if _, attempts, deferred, _ = outboxState(t, s, bad); attempts != 3 || !deferred {
		t.Fatalf("after 3 rejections attempts=%d deferred=%v; want 3 and on backoff", attempts, deferred)
	}

	// On backoff it is not offered again, so it cannot occupy the claim window...
	offered := 0
	if _, err := s.Drain(ctx, 10, drainOpts, func(rows []OutboxRow) PublishOutcome {
		offered = len(rows)
		return PublishOutcome{}
	}); err != nil {
		t.Fatalf("drain during backoff: %v", err)
	}
	if offered != 0 {
		t.Fatalf("a row on backoff was offered again (%d rows)", offered)
	}
	// ...but it is NOT lost: when due it is retried, and publishes once Kafka accepts it.
	if _, err := s.pool.Exec(ctx, `UPDATE outbox SET next_attempt_at = now() - interval '1 second' WHERE id = $1`, bad); err != nil {
		t.Fatal(err)
	}
	st, err := s.Drain(ctx, 10, drainOpts, func(rows []OutboxRow) PublishOutcome {
		if len(rows) != 1 || rows[0].ID != bad {
			t.Fatalf("due retry offered %v, want only the backed-off row", rows)
		}
		return PublishOutcome{}
	})
	if err != nil || st.Published != 1 {
		t.Fatalf("recovery drain: published=%d err=%v", st.Published, err)
	}
	if pub, _, _, _ := outboxState(t, s, bad); !pub {
		t.Fatal("the backed-off row was never published after the cause cleared")
	}
}

// Enough permanently rejected rows to fill the whole claim window must not stop
// the rows behind them — the head-of-line block the old ordering allowed.
func TestDrain_DeferredRowsCannotStarveTheQueue(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 12)
	ctx := context.Background()
	for _, id := range ids[:10] { // the 10 OLDEST are on backoff
		if _, err := s.pool.Exec(ctx,
			`UPDATE outbox SET publish_attempts = 5, next_attempt_at = now() + interval '5 minutes' WHERE id = $1`, id); err != nil {
			t.Fatal(err)
		}
	}
	var got []string
	st, err := s.Drain(ctx, 10, drainOpts, func(rows []OutboxRow) PublishOutcome {
		for _, r := range rows {
			got = append(got, r.ID)
		}
		return PublishOutcome{}
	})
	if err != nil || st.Published != 2 {
		t.Fatalf("published=%d err=%v; the two healthy rows behind ten deferred ones must still go out", st.Published, err)
	}
	if got[0] != ids[10] || got[1] != ids[11] {
		t.Fatalf("offered %v, want the two healthy rows in order", got)
	}
}

// A long outage never strands anything: attempts climb, nothing is quarantined,
// and every row publishes once the broker is back.
func TestDrain_ProlongedBrokerFailureKeepsEverythingAndRecovers(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 5)
	ctx := context.Background()

	down := errors.New("kafka: all brokers down")
	const rounds = 700 // far past the old cap of 600 that quarantined rows after ~5 minutes
	for i := 0; i < rounds; i++ {
		if _, err := s.Drain(ctx, 10, drainOpts, func([]OutboxRow) PublishOutcome {
			return PublishOutcome{BatchErr: down}
		}); !errors.Is(err, down) {
			t.Fatalf("round %d err = %v, want the publish error", i, err)
		}
	}
	for _, id := range ids {
		pub, attempts, _, _ := outboxState(t, s, id)
		var dead bool
		_ = s.pool.QueryRow(ctx, `SELECT dead_lettered_at IS NOT NULL FROM outbox WHERE id = $1`, id).Scan(&dead)
		if pub || dead || attempts != rounds {
			t.Fatalf("row %s after %d failures: published=%v dead=%v attempts=%d; want unpublished, not quarantined, %d attempts",
				id, rounds, pub, dead, attempts, rounds)
		}
	}
	st, err := s.Drain(ctx, 10, drainOpts, func([]OutboxRow) PublishOutcome { return PublishOutcome{} })
	if err != nil || st.Published != 5 {
		t.Fatalf("recovery: published=%d err=%v, want all 5", st.Published, err)
	}
}

// Replicas race for batches with FOR UPDATE SKIP LOCKED: every row goes to exactly
// one of them, none are skipped.
func TestDrain_ConcurrentWorkersPublishEveryRowExactlyOnce(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	const total = 300
	ids := seedOutbox(t, s, total)
	ctx := context.Background()

	var mu sync.Mutex
	seen := map[string]int{}
	var wg sync.WaitGroup
	var idle atomic.Int32
	for w := 0; w < 4; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for idle.Load() < 3 {
				st, err := s.Drain(ctx, 20, drainOpts, func(rows []OutboxRow) PublishOutcome {
					time.Sleep(2 * time.Millisecond) // hold the locks long enough to overlap
					mu.Lock()
					for _, r := range rows {
						seen[r.ID]++
					}
					mu.Unlock()
					return PublishOutcome{}
				})
				if err != nil {
					t.Errorf("drain: %v", err)
					return
				}
				if st.Published == 0 {
					idle.Add(1)
				}
			}
		}()
	}
	wg.Wait()

	for _, id := range ids {
		if seen[id] != 1 {
			t.Fatalf("row %s was handed to publishers %d times, want exactly 1", id, seen[id])
		}
	}
	if len(seen) != total {
		t.Fatalf("%d distinct rows published, want %d", len(seen), total)
	}
}

// A publisher that dies mid-batch (context cancelled, process killed) leaves its
// rows unpublished and unlocked for the next worker.
func TestDrain_InterruptedWorkerLeavesRowsForTheNext(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 4)

	ctx, cancel := context.WithCancel(context.Background())
	_, err := s.Drain(ctx, 10, drainOpts, func([]OutboxRow) PublishOutcome {
		cancel() // "crash": the worker's context ends while it holds the claim
		return PublishOutcome{BatchErr: ctx.Err()}
	})
	if err == nil {
		t.Fatal("interrupted drain reported success")
	}
	for _, id := range ids {
		if pub, _, _, _ := outboxState(t, s, id); pub {
			t.Fatalf("row %s marked published by an interrupted worker", id)
		}
	}
	st, err := s.Drain(context.Background(), 10, drainOpts, func([]OutboxRow) PublishOutcome { return PublishOutcome{} })
	if err != nil || st.Published != 4 {
		t.Fatalf("next worker published=%d err=%v, want all 4 (locks released, rows intact)", st.Published, err)
	}
}

func TestOutboxBacklog_ReportsPendingDeferredAndOldestAge(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 3) // created from an hour ago
	ctx := context.Background()
	if _, err := s.pool.Exec(ctx, `UPDATE outbox SET next_attempt_at = now() + interval '1 minute' WHERE id = $1`, ids[2]); err != nil {
		t.Fatal(err)
	}
	b, err := s.OutboxBacklog(ctx)
	if err != nil {
		t.Fatalf("backlog: %v", err)
	}
	if b.Pending != 2 || b.Deferred != 1 {
		t.Fatalf("pending=%d deferred=%d, want 2 and 1", b.Pending, b.Deferred)
	}
	if b.OldestAgeSeconds < 3500 {
		t.Fatalf("oldest age = %.0fs, want ~1h (the seeded rows are an hour old)", b.OldestAgeSeconds)
	}
	resetOutbox(t, s)
	if b, _ = s.OutboxBacklog(ctx); b.Pending != 0 || b.OldestAgeSeconds != 0 {
		t.Fatalf("empty queue reported pending=%d age=%.0f, want zeros", b.Pending, b.OldestAgeSeconds)
	}
}

// The wake-up fires when the inserting transaction COMMITS — not before — and a
// burst coalesces. It is a hint: this proves delivery, the poller tests prove the
// fallback when it does not arrive.
func TestListenOutbox_SignalsOnCommitNotBefore(t *testing.T) {
	s := lifecycleStore(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	wake := make(chan struct{}, 1)
	up := make(chan bool, 4)
	go s.ListenOutbox(ctx, wake, func(v bool) { up <- v }, func(error) {})
	select {
	case v := <-up:
		if !v {
			t.Fatal("listener reported down at start")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("listener never came up")
	}
	// The listener announces itself with one wake-up; consume it.
	select {
	case <-wake:
	case <-time.After(2 * time.Second):
		t.Fatal("no initial wake-up")
	}

	tx, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if err := insertOutbox(ctx, tx, "k", events.MessageCreated{EventID: uuid.NewString(), Type: events.TypeMessageCreated}); err != nil {
		t.Fatalf("insertOutbox: %v", err)
	}
	select {
	case <-wake:
		t.Fatal("woken before the transaction committed: the row was not yet visible")
	case <-time.After(300 * time.Millisecond):
	}
	start := time.Now()
	if err := tx.Commit(ctx); err != nil {
		t.Fatal(err)
	}
	select {
	case <-wake:
		t.Logf("wake-up %v after commit", time.Since(start))
	case <-time.After(2 * time.Second):
		t.Fatal("no wake-up after the outbox row committed")
	}
}

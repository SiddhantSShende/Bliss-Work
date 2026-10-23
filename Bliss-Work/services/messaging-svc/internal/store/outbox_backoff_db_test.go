package store

// Regression tests for how the outbox backoff counts failures and how the
// backlog age is measured. Same opt-in harness as outbox_drain_db_test.go.

import (
	"context"
	"errors"
	"testing"
)

func rejectRows(ids ...string) func([]OutboxRow) PublishOutcome {
	return func(rows []OutboxRow) PublishOutcome {
		out := PublishOutcome{Failed: map[string]RowFailure{}}
		for _, r := range rows {
			for _, id := range ids {
				if r.ID == id {
					out.Failed[id] = RowFailure{Err: errors.New("kafka: rejected"), Defer: true}
				}
			}
		}
		return out
	}
}

func secondsUntilRetry(t *testing.T, s *Store, id string) float64 {
	t.Helper()
	var secs *float64
	if err := s.pool.QueryRow(context.Background(),
		`SELECT EXTRACT(EPOCH FROM (next_attempt_at - now()))::float8 FROM outbox WHERE id = $1`, id).Scan(&secs); err != nil {
		t.Fatal(err)
	}
	if secs == nil {
		return 0
	}
	return *secs
}

// After a long broker outage a row has hundreds of publish_attempts. The first
// time the broker then rejects that row specifically, it must get the normal pace
// (and the third rejection a ~1 s backoff) — not the 5-minute cap that
// publish_attempts as the exponent produced.
func TestDrain_BackoffCountsRowRejectionsNotOutageAttempts(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	id := seedOutbox(t, s, 1)[0]
	ctx := context.Background()

	down := errors.New("kafka: all brokers down")
	for i := 0; i < 300; i++ { // a long outage: every failure is whole-batch
		if _, err := s.Drain(ctx, 10, drainOpts, func([]OutboxRow) PublishOutcome {
			return PublishOutcome{BatchErr: down}
		}); !errors.Is(err, down) {
			t.Fatalf("outage round %d: %v", i, err)
		}
	}

	reject := rejectRows(id)
	for n := 1; n <= 2; n++ { // the first two rejections keep the normal pace
		if _, err := s.Drain(ctx, 10, drainOpts, reject); err != nil {
			t.Fatal(err)
		}
		if _, _, deferred, _ := outboxState(t, s, id); deferred {
			t.Fatalf("rejection %d after an outage deferred the row (%.0fs); the outage's attempts leaked into the per-row backoff",
				n, secondsUntilRetry(t, s, id))
		}
	}
	if _, err := s.Drain(ctx, 10, drainOpts, reject); err != nil { // third: backoff starts at ~1 s
		t.Fatal(err)
	}
	if d := secondsUntilRetry(t, s, id); d <= 0 || d > 5 {
		t.Fatalf("third rejection deferred the row by %.1fs, want the first backoff step (~1s)", d)
	}
	if _, attempts, _, _ := outboxState(t, s, id); attempts != 303 {
		t.Fatalf("publish_attempts = %d, want 303: the total of failed attempts is still kept", attempts)
	}
}

// One broker-rejected row on backoff must not make the backlog age (which the
// stale-event alerts page on) read as a stuck pipeline.
func TestOutboxBacklog_OldestAgeIgnoresDeferredRows(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 2) // both created ~1h ago
	ctx := context.Background()
	if _, err := s.pool.Exec(ctx,
		`UPDATE outbox SET next_attempt_at = now() + interval '5 minutes' WHERE id = $1`, ids[0]); err != nil {
		t.Fatal(err)
	}
	if _, err := s.pool.Exec(ctx,
		`UPDATE outbox SET created_at = now() - interval '2 seconds' WHERE id = $1`, ids[1]); err != nil {
		t.Fatal(err)
	}
	b, err := s.OutboxBacklog(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if b.Pending != 1 || b.Deferred != 1 {
		t.Fatalf("pending=%d deferred=%d, want 1 and 1", b.Pending, b.Deferred)
	}
	if b.OldestAgeSeconds > 60 {
		t.Fatalf("oldest age = %.0fs, but the hour-old row is deferred and the eligible one is 2s old", b.OldestAgeSeconds)
	}

	// Only deferred rows left: nothing is eligible, so nothing is "waiting on the publisher".
	if _, err := s.pool.Exec(ctx, `UPDATE outbox SET published_at = now() WHERE id = $1`, ids[1]); err != nil {
		t.Fatal(err)
	}
	if b, _ = s.OutboxBacklog(ctx); b.Pending != 0 || b.Deferred != 1 || b.OldestAgeSeconds != 0 {
		t.Fatalf("only a deferred row: pending=%d deferred=%d age=%.0f, want 0, 1, 0", b.Pending, b.Deferred, b.OldestAgeSeconds)
	}
}

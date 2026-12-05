package store

import (
	"context"
	"testing"
	"time"
)

// A publish that outlasts the lease keeps its claim (renewal), and renewal never changes who owns or completes the rows.
func TestDrain_LeaseIsRenewedWhileAPublishIsInFlight(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	ids := seedOutbox(t, s, 3)
	old := leaseRenewInterval
	leaseRenewInterval = 200 * time.Millisecond
	defer func() { leaseRenewInterval = old }()

	var first, later float64
	left := func() float64 {
		var v float64
		if err := s.pool.QueryRow(context.Background(),
			`SELECT coalesce(max(extract(epoch FROM (lease_until - now()))), -1)::float8 FROM outbox WHERE lease_owner IS NOT NULL AND published_at IS NULL`).Scan(&v); err != nil {
			t.Fatal(err)
		}
		return v
	}
	st, err := s.Drain(context.Background(), 10, drainOpts, func([]OutboxRow) PublishOutcome {
		// shorten the live lease to 1 s, as if the publish had been running for ~29 s, then keep publishing for 1.5 s
		if _, err := s.pool.Exec(context.Background(), `UPDATE outbox SET lease_until = now() + interval '1 second' WHERE lease_owner IS NOT NULL AND published_at IS NULL`); err != nil {
			t.Fatal(err)
		}
		first = left()
		time.Sleep(1500 * time.Millisecond)
		later = left()
		return PublishOutcome{}
	})
	if err != nil || st.Published != 3 {
		t.Fatalf("published=%d err=%v, want 3", st.Published, err)
	}
	if first > 1.5 || later < 20 {
		t.Fatalf("lease not renewed during the publish: %.1fs left at the start, %.1fs after 1.5 s (want ~30)", later, first)
	}
	for _, id := range ids {
		if pub, _, _, _ := outboxState(t, s, id); !pub {
			t.Fatalf("row %s not published", id)
		}
	}
	if n := left(); n != -1 {
		t.Fatalf("a lease is left behind after completion (%.1f)", n)
	}
}

// A stale worker (its rows were reclaimed by another owner) cannot renew: renewal is owner-fenced and ends on 0 rows.
func TestRenewLease_IsOwnerFencedAndStopsWhenTheClaimIsGone(t *testing.T) {
	s := lifecycleStore(t)
	resetOutbox(t, s)
	seedOutbox(t, s, 2)
	old := leaseRenewInterval
	leaseRenewInterval = 50 * time.Millisecond
	defer func() { leaseRenewInterval = old }()
	if _, err := s.pool.Exec(context.Background(), `UPDATE outbox SET lease_owner = 'someone-else', lease_until = now() + interval '5 seconds' WHERE published_at IS NULL`); err != nil {
		t.Fatal(err)
	}
	done := make(chan struct{})
	go func() { s.renewLease(context.Background(), "stale-owner"); close(done) }()
	select {
	case <-done:
	case <-time.After(3 * time.Second):
		t.Fatal("renewal for a claim this owner no longer holds did not stop")
	}
	var owner string
	var left float64
	if err := s.pool.QueryRow(context.Background(), `SELECT lease_owner, extract(epoch FROM (lease_until - now()))::float8 FROM outbox WHERE published_at IS NULL LIMIT 1`).Scan(&owner, &left); err != nil {
		t.Fatal(err)
	}
	if owner != "someone-else" || left > 6 {
		t.Fatalf("stale renewal touched the other owner's lease: owner=%s left=%.1f", owner, left)
	}
}

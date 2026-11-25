package store

// The "10 minutes left" claim (ClaimEndingSoonCalls), against a real Postgres
// under the same opt-in rules as calls_lifecycle_db_test.go (see its header):
// MESSAGING_TEST_DATABASE_URL, least-privilege role, so RLS really applies.
//
// What matters here is exactly-once delivery per END TIME across replicas, and
// that a moved end time re-arms the notice instead of being swallowed — both are
// properties of rows, so they are asserted on rows.

import (
	"context"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

func claimedIDs(calls []*CallDTO) map[string]bool {
	out := map[string]bool{}
	for _, c := range calls {
		out[c.ID] = true
	}
	return out
}

func claimOnce(t *testing.T, s *Store) map[string]bool {
	t.Helper()
	calls, err := s.ClaimEndingSoonCalls(context.Background(), EndingWarnWindow, 1000)
	if err != nil {
		t.Fatalf("ClaimEndingSoonCalls: %v", err)
	}
	return claimedIDs(calls)
}

func setCall(t *testing.T, s *Store, id, set string, args ...any) {
	t.Helper()
	ctx := context.Background()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE calls SET `+set+` WHERE id = $1`, append([]any{id}, args...)...)
		return err
	}); err != nil {
		t.Fatalf("update call: %v", err)
	}
}

func TestEndingSoonClaimsOnlyInsideTheWindowAndOnlyOnce(t *testing.T) {
	s := lifecycleStore(t)
	inside := seedLiveCall(t, s, ahead(9*time.Minute))
	outside := seedLiveCall(t, s, ahead(11*time.Minute))
	noEnd := seedLiveCall(t, s, nil)
	overdue := seedLiveCall(t, s, ago(time.Minute))

	got := claimOnce(t, s)
	if !got[inside.id] {
		t.Fatal("a call ending in 9 minutes was not claimed")
	}
	for name, c := range map[string]liveCall{"11 min": outside, "no end": noEnd, "already over": overdue} {
		if got[c.id] {
			t.Errorf("call with %s must not be warned", name)
		}
	}
	if again := claimOnce(t, s); again[inside.id] {
		t.Fatal("the same end time was claimed twice")
	}
}

func TestEndingSoonIgnoresCallsThatAreNotLive(t *testing.T) {
	s := lifecycleStore(t)
	ended := seedLiveCall(t, s, ahead(5*time.Minute))
	setCall(t, s, ended.id, `status = 'ENDED'`)
	cancelled := seedLiveCall(t, s, ahead(5*time.Minute))
	setCall(t, s, cancelled.id, `status = 'CANCELLED'`)
	scheduled := seedLiveCall(t, s, ahead(5*time.Minute))
	setCall(t, s, scheduled.id, `status = 'SCHEDULED'`)

	got := claimOnce(t, s)
	for _, c := range []liveCall{ended, cancelled, scheduled} {
		if got[c.id] {
			t.Errorf("call %s (not LIVE) was warned", c.id)
		}
	}
}

func TestEndingSoonIsRearmedByAChangedEndTimeAndNotByTheOldOne(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, ahead(9*time.Minute))
	if !claimOnce(t, s)[c.id] {
		t.Fatal("first claim missing")
	}

	// Extended well past the window: nothing to say now, and the old claim must
	// not leak into the new end time.
	setCall(t, s, c.id, `ends_at = now() + interval '40 minutes'`)
	if claimOnce(t, s)[c.id] {
		t.Fatal("warned for an end time that is 40 minutes away")
	}
	// Later it comes inside the window for the NEW end: warned again, once.
	setCall(t, s, c.id, `ends_at = now() + interval '8 minutes'`)
	if !claimOnce(t, s)[c.id] {
		t.Fatal("a moved end time must be warned for again once it is inside the window")
	}
	if claimOnce(t, s)[c.id] {
		t.Fatal("the moved end time was claimed twice")
	}
}

func TestEndingSoonAcrossConcurrentSweepersIsExactlyOnce(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, ahead(7*time.Minute))

	var wg sync.WaitGroup
	var mu sync.Mutex
	won := 0
	start := make(chan struct{})
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			<-start
			if claimOnce(t, s)[c.id] {
				mu.Lock()
				won++
				mu.Unlock()
			}
		}()
	}
	close(start)
	wg.Wait()
	if won != 1 {
		t.Fatalf("%d sweepers claimed the same notice, want exactly 1", won)
	}
}

func TestEndingSoonReleaseLetsTheNextSweepRetry(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, ahead(6*time.Minute))
	if !claimOnce(t, s)[c.id] {
		t.Fatal("first claim missing")
	}
	if err := s.ReleaseEndingWarning(context.Background(), c.id); err != nil {
		t.Fatalf("release: %v", err)
	}
	if !claimOnce(t, s)[c.id] {
		t.Fatal("a released notice was not retried")
	}
}

package store

// Lost-webhook reconciliation — see calls_reconcile.go. Each test is one of the
// rules in that file's header, because a violation of any of them is either a
// meeting that never closes or a person thrown out of one that is running.

import (
	"context"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

const reconGrace = 90 * time.Second

// seededSessions gives both people of a seedLiveCall an SFU-confirmed session, the
// state every real participant is in once their join webhook has landed.
func seededSessions(t *testing.T, s *Store) liveCall {
	t.Helper()
	c := seedLiveCall(t, s, ahead(time.Hour))
	for _, u := range []string{c.host, c.guest} {
		if err := s.MarkJoinedFromSFU(context.Background(), c.id, u, "PA_"+u[:8]); err != nil {
			t.Fatal(err)
		}
	}
	return c
}

func inSFU(users ...string) map[string]struct{} {
	m := map[string]struct{}{}
	for _, u := range users {
		m[u] = struct{}{}
	}
	return m
}

func ageMarkers(t *testing.T, s *Store, callID string, by time.Duration) {
	t.Helper()
	if err := s.withBypass(context.Background(), func(tx pgx.Tx) error {
		_, err := tx.Exec(context.Background(), `
			UPDATE call_participants SET sfu_missing_since = sfu_missing_since - $2::interval
			WHERE call_id = $1 AND sfu_missing_since IS NOT NULL`, callID, by)
		return err
	}); err != nil {
		t.Fatal(err)
	}
}

func marker(t *testing.T, s *Store, callID, user string) *time.Time {
	t.Helper()
	var m *time.Time
	if err := s.withBypass(context.Background(), func(tx pgx.Tx) error {
		return tx.QueryRow(context.Background(), `
			SELECT sfu_missing_since FROM call_participants WHERE call_id = $1 AND user_id = $2`, callID, user).Scan(&m)
	}); err != nil {
		t.Fatal(err)
	}
	return m
}

func reconcile(t *testing.T, s *Store, callID string, connected map[string]struct{}) *ReconcileResult {
	t.Helper()
	r, err := s.ReconcilePresence(context.Background(), callID, connected, reconGrace)
	if err != nil {
		t.Fatalf("ReconcilePresence: %v", err)
	}
	return r
}

// Rule 2 — the first observation only remembers; a row is closed only after the
// whole grace, and the CALL is never closed by this at all.
func TestReconcile_AbsenceIsRememberedThenActedOnOnlyAfterTheGrace(t *testing.T) {
	s := lifecycleStore(t)
	c := seededSessions(t, s)

	first := reconcile(t, s, c.id, inSFU()) // the SFU lists nobody
	if first.Marked != 2 || len(first.Closed) != 0 {
		t.Fatalf("first pass: marked=%d closed=%d, want 2 marked and nothing closed", first.Marked, len(first.Closed))
	}
	if n := openParticipants(t, s, c.id); n != 2 {
		t.Fatal("the first absence closed a row; a temporary interruption would be a departure")
	}

	again := reconcile(t, s, c.id, inSFU())
	if again.Marked != 0 || len(again.Closed) != 0 {
		t.Fatalf("an immediate second pass acted: marked=%d closed=%d", again.Marked, len(again.Closed))
	}

	ageMarkers(t, s, c.id, reconGrace+time.Second)
	last := reconcile(t, s, c.id, inSFU())
	if len(last.Closed) != 2 {
		t.Fatalf("absent for the whole grace and still absent: closed=%d, want 2", len(last.Closed))
	}
	if n := openParticipants(t, s, c.id); n != 0 {
		t.Fatalf("%d rows still open", n)
	}
	requireLive(t, s, c.id, "reconciliation closes rows, never the call")
}

func TestReconcile_EnforcesAtLeastNinetySecondsEvenWhenCallerRequestsLess(t *testing.T) {
	s := lifecycleStore(t)
	c := seededSessions(t, s)
	reconcile(t, s, c.id, inSFU())
	ageMarkers(t, s, c.id, 30*time.Second)

	r, err := s.ReconcilePresence(context.Background(), c.id, inSFU(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	if len(r.Closed) != 0 || openParticipants(t, s, c.id) != 2 {
		t.Fatal("reconciliation closed participants before the full 90-second minimum grace")
	}
}

// Rule 2 — a reconnect in flight always wins: each join path clears the marker.
func TestReconcile_EveryJoinPathClearsAPendingAbsence(t *testing.T) {
	ctx := context.Background()
	for name, rejoin := range map[string]func(*Store, liveCall) error{
		"a token request": func(s *Store, c liveCall) error { return s.MarkJoined(ctx, c.orgID, c.host, c.id) },
		"a new SFU session": func(s *Store, c liveCall) error {
			_, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, "PA_reconnected", time.Now())
			return err
		},
	} {
		t.Run(name, func(t *testing.T) {
			s := lifecycleStore(t)
			c := seededSessions(t, s)
			reconcile(t, s, c.id, inSFU())
			if marker(t, s, c.id, c.host) == nil {
				t.Fatal("fixture: the absence was not recorded")
			}
			if err := rejoin(s, c); err != nil {
				t.Fatal(err)
			}
			if marker(t, s, c.id, c.host) != nil {
				t.Fatalf("%s left the absence marker in place", name)
			}
			ageMarkers(t, s, c.id, 24*time.Hour)
			r := reconcile(t, s, c.id, inSFU(c.guest))
			for _, cl := range r.Closed {
				if cl.UserID == c.host {
					t.Fatalf("closed a participant who had just rejoined via %s", name)
				}
			}
		})
	}
}

// Rule 2 — being listed by the SFU is a confirmation; the absence clock restarts.
func TestReconcile_ReappearingInTheSFUClearsTheAbsence(t *testing.T) {
	s := lifecycleStore(t)
	c := seededSessions(t, s)
	reconcile(t, s, c.id, inSFU(c.guest))
	if marker(t, s, c.id, c.host) == nil {
		t.Fatal("fixture: host should be marked absent")
	}
	r := reconcile(t, s, c.id, inSFU(c.host, c.guest))
	if r.Confirmed != 1 || marker(t, s, c.id, c.host) != nil {
		t.Fatalf("host listed again: confirmed=%d marker=%v, want it cleared", r.Confirmed, marker(t, s, c.id, c.host))
	}
	// Absent again later: a NEW clock, not the old aged one.
	reconcile(t, s, c.id, inSFU(c.guest))
	m := marker(t, s, c.id, c.host)
	if m == nil || time.Since(*m) > time.Minute {
		t.Fatalf("a second absence must start a fresh clock, marker=%v", m)
	}
}

// Rule 3 — the SFU's silence about someone it never saw means nothing.
func TestReconcile_NeverActsOnARowTheSFUNeverConfirmed(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, ahead(time.Hour)) // joined, but no session_id: no SFU webhook ever seen
	ids, err := s.ReconcileCandidates(context.Background(), ReconcileCandidateLimit)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range ids {
		if id == c.id {
			t.Fatal("a call whose people the SFU never confirmed was offered for reconciliation")
		}
	}
	// And even if asked directly, the rows are not touched.
	r := reconcile(t, s, c.id, inSFU())
	if r.Marked != 0 || len(r.Closed) != 0 {
		t.Fatalf("acted on unconfirmed rows: marked=%d closed=%d", r.Marked, len(r.Closed))
	}
}

// Rule 4 + the real purpose — a phantom-only meeting finally ends, in two
// separate graces, and never sooner.
func TestReconcile_PhantomOnlyMeetingEndsOnlyAfterBothGraces(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seededSessions(t, s)

	reconcile(t, s, c.id, inSFU())
	ageMarkers(t, s, c.id, reconGrace+time.Second)
	if r := reconcile(t, s, c.id, inSFU()); len(r.Closed) != 2 {
		t.Fatalf("closed=%d, want both phantoms", len(r.Closed))
	}
	// Both rows were closed just now, so the empty rule's own grace has not run.
	ended, err := s.ExpireEmptyCalls(ctx, reconGrace, OverdueSweepLimit)
	if err != nil || endedContains(ended, c.id) {
		t.Fatalf("the call ended in the same breath as its phantoms were closed (err=%v)", err)
	}
	backdateDeparture(t, s, c.id, reconGrace+time.Second)
	ended, err = s.ExpireEmptyCalls(ctx, reconGrace, OverdueSweepLimit)
	if err != nil || !endedContains(ended, c.id) {
		t.Fatalf("the empty rule did not end the call after its own grace (err=%v)", err)
	}
}

// Rule 5 — repeating a pass, or racing two replicas, changes nothing more.
func TestReconcile_IsIdempotentAndSafeAcrossReplicas(t *testing.T) {
	s1 := lifecycleStore(t)
	s2 := lifecycleStore(t)
	c := seededSessions(t, s1)
	reconcile(t, s1, c.id, inSFU())
	ageMarkers(t, s1, c.id, reconGrace+time.Second)

	var wg sync.WaitGroup
	var closed atomic.Int32
	for _, st := range []*Store{s1, s2, s1, s2} {
		wg.Add(1)
		go func(st *Store) {
			defer wg.Done()
			r, err := st.ReconcilePresence(context.Background(), c.id, inSFU(), reconGrace)
			if err != nil {
				t.Errorf("concurrent ReconcilePresence: %v", err)
				return
			}
			closed.Add(int32(len(r.Closed)))
		}(st)
	}
	wg.Wait()
	if n := closed.Load(); n != 2 {
		t.Fatalf("four concurrent passes closed %d rows in total, want exactly 2 (each phantom closed once)", n)
	}
	if again := reconcile(t, s1, c.id, inSFU()); len(again.Closed) != 0 {
		t.Fatal("a repeat pass closed something that was already closed")
	}
}

// The reconciler must not undo an explicit departure or invent a presence: a row
// already closed stays as it is even if the SFU still lists the person for the
// few milliseconds before their client drops the connection.
func TestReconcile_NeverReopensARowAndIgnoresClosedOnes(t *testing.T) {
	s := lifecycleStore(t)
	c := seededSessions(t, s)
	if _, _, _, err := s.LeaveCallConnectionLost(context.Background(), c.orgID, c.guest, c.id); err != nil {
		t.Fatal(err)
	}
	reconcile(t, s, c.id, inSFU(c.host, c.guest)) // the SFU still lists the guest
	if row := getParticipantRow(t, s, c.id, c.guest); row.leftAt == nil {
		t.Fatal("the reconciler re-opened a row the participant had just closed")
	}
}

func TestReconcile_StaleJoinAfterClosureCannotReplaceSessionOrReopen(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seededSessions(t, s)
	reconcile(t, s, c.id, inSFU(c.guest))
	ageMarkers(t, s, c.id, reconGrace+time.Second)
	if r := reconcile(t, s, c.id, inSFU(c.guest)); len(r.Closed) != 1 {
		t.Fatalf("reconciliation closed %d rows, want the absent host only", len(r.Closed))
	}

	var originalSID *string
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `
			SELECT session_id FROM call_participants WHERE call_id = $1 AND user_id = $2`,
			c.id, c.host).Scan(&originalSID)
	}); err != nil {
		t.Fatal(err)
	}
	closed := getParticipantRow(t, s, c.id, c.host)
	if closed.leftAt == nil {
		t.Fatal("fixture: reconciliation did not close the missing host")
	}

	for name, at := range map[string]time.Time{
		"stale event time":   closed.leftAt.Add(-presenceResurrectSkew - time.Second),
		"missing event time": {},
	} {
		t.Run(name, func(t *testing.T) {
			restored, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, "PA_stale", at)
			if err != nil {
				t.Fatal(err)
			}
			if restored {
				t.Fatal("a stale or untimed webhook reopened the reconciled row")
			}
			if got := getParticipantRow(t, s, c.id, c.host); got.leftAt == nil {
				t.Fatal("a stale or untimed webhook cleared left_at")
			}
			var gotSID *string
			if err := s.withBypass(ctx, func(tx pgx.Tx) error {
				return tx.QueryRow(ctx, `
					SELECT session_id FROM call_participants WHERE call_id = $1 AND user_id = $2`,
					c.id, c.host).Scan(&gotSID)
			}); err != nil {
				t.Fatal(err)
			}
			if gotSID == nil || originalSID == nil || *gotSID != *originalSID {
				t.Fatalf("stale webhook replaced session_id: got %v, want %v", gotSID, originalSID)
			}
		})
	}

	if err := s.MarkJoined(ctx, c.orgID, c.host, c.id); err != nil {
		t.Fatal(err)
	}
	if recorded, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, "PA_stale"); err != nil || recorded {
		t.Fatalf("stale departure after token reconnect: recorded=%v err=%v", recorded, err)
	}
	if row := getParticipantRow(t, s, c.id, c.host); row.leftAt != nil {
		t.Fatal("stale session departure closed the participant after token reconnect")
	}
}

// Not LIVE → nothing to reconcile, and no error.
func TestReconcile_SkipsACallThatIsNotLive(t *testing.T) {
	s := lifecycleStore(t)
	c := seededSessions(t, s)
	if _, err := s.EndCall(context.Background(), c.orgID, c.host, c.id); err != nil {
		t.Fatal(err)
	}
	if r := reconcile(t, s, c.id, inSFU()); !r.Skipped {
		t.Fatal("an ended call was reconciled")
	}
}

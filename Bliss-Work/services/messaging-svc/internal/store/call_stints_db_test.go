package store

// The stint ledger (migration 0045): one row per CONTINUOUS stretch a person spent
// in a call, kept by a trigger on call_participants' presence transition.
//
// call_participants holds one row per (call, user) and a rejoin reuses it, so the
// roster alone cannot say "09:00-09:20 and again 09:45-10:30". These tests run real
// statements against a real table — the same reason as calls_stale_participant_left_db_test.go;
// see calls_lifecycle_db_test.go's header for the harness (opt-in via MESSAGING_TEST_DATABASE_URL).

import (
	"context"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

type stintRow struct {
	ID               string
	JoinedAt         time.Time
	LeftAt           *time.Time
	OrgID, CallOrgID string
	Origin           string
}

func stintsFor(t *testing.T, s *Store, callID, userID string) []stintRow {
	t.Helper()
	ctx := context.Background()
	var out []stintRow
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT id::text, joined_at, left_at, org_id::text, call_org_id::text, origin
			  FROM call_participant_stints WHERE call_id = $1 AND user_id = $2 ORDER BY joined_at, id`, callID, userID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r stintRow
			if err := rows.Scan(&r.ID, &r.JoinedAt, &r.LeftAt, &r.OrgID, &r.CallOrgID, &r.Origin); err != nil {
				return err
			}
			out = append(out, r)
		}
		return rows.Err()
	}); err != nil {
		t.Fatalf("read stints: %v", err)
	}
	return out
}

// rejoin is the statement calls.go uses when a person enters the room again
// (token issuance): joined_at keeps the FIRST join, left_at is cleared.
func rejoin(t *testing.T, s *Store, callID, userID string) {
	t.Helper()
	ctx := context.Background()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			UPDATE call_participants
			   SET joined_at = COALESCE(joined_at, now()), left_at = NULL, waiting_since = NULL
			 WHERE call_id = $1 AND user_id = $2`, callID, userID)
		return err
	}); err != nil {
		t.Fatalf("rejoin: %v", err)
	}
}

func cleanupStints(t *testing.T, s *Store, callID string) {
	t.Cleanup(func() {
		_ = s.withBypass(context.Background(), func(tx pgx.Tx) error {
			_, err := tx.Exec(context.Background(), `DELETE FROM call_participant_stints WHERE call_id = $1`, callID)
			return err
		})
	})
}

func TestStints_PresentParticipantsEachGetOneOpenStint(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	for _, u := range []string{c.host, c.guest} {
		got := stintsFor(t, s, c.id, u)
		if len(got) != 1 || got[0].LeftAt != nil || got[0].Origin != "trigger" {
			t.Fatalf("user %s: want exactly one open trigger stint, got %+v", u, got)
		}
	}
}

func TestStints_LeavingClosesThe_Stint_AndARejoinIsASecondOne(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)

	if err := s.MarkJoinedFromSFU(ctx, c.id, c.guest, "PA_1"); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, "PA_1"); err != nil {
		t.Fatal(err)
	}
	first := stintsFor(t, s, c.id, c.guest)
	if len(first) != 1 || first[0].LeftAt == nil {
		t.Fatalf("after leaving: want one CLOSED stint, got %+v", first)
	}
	time.Sleep(20 * time.Millisecond) // distinct transaction timestamps

	rejoin(t, s, c.id, c.guest)
	got := stintsFor(t, s, c.id, c.guest)
	if len(got) != 2 {
		t.Fatalf("after rejoining: want TWO stints (the first preserved), got %+v", got)
	}
	if got[0].LeftAt == nil || got[1].LeftAt != nil {
		t.Fatalf("want [closed, open], got %+v", got)
	}
	if !got[1].JoinedAt.After(*got[0].LeftAt) && !got[1].JoinedAt.Equal(*got[0].LeftAt) {
		t.Fatalf("the second stint must start at or after the first ended: %+v", got)
	}
	// the roster row still shows the FIRST join — this is exactly the information the ledger adds
	var rosterJoined time.Time
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT joined_at FROM call_participants WHERE call_id=$1 AND user_id=$2`, c.id, c.guest).Scan(&rosterJoined)
	})
	if !rosterJoined.Before(got[1].JoinedAt) {
		t.Fatalf("roster joined_at %v should predate the rejoin %v", rosterJoined, got[1].JoinedAt)
	}
}

func TestStints_AReconnectIsOneContinuousStint_AndAStaleLeaveDoesNotSplitIt(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)

	_ = s.MarkJoinedFromSFU(ctx, c.id, c.guest, "PA_old")
	_ = s.MarkJoinedFromSFU(ctx, c.id, c.guest, "PA_new")                         // network flap: new connection, same person
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, "PA_old"); err != nil { // late echo of the old one
		t.Fatal(err)
	}
	got := stintsFor(t, s, c.id, c.guest)
	if len(got) != 1 || got[0].LeftAt != nil {
		t.Fatalf("a reconnect must stay ONE open stint, got %+v", got)
	}
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, "PA_new"); err != nil {
		t.Fatal(err)
	}
	got = stintsFor(t, s, c.id, c.guest)
	if len(got) != 1 || got[0].LeftAt == nil {
		t.Fatalf("the current connection leaving closes it: %+v", got)
	}
}

func TestStints_UnrelatedRosterUpdatesNeverCreateOrDuplicateStints(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	for i := 0; i < 5; i++ {
		_ = s.withBypass(ctx, func(tx pgx.Tx) error { // waiting_since / session_id churn, no presence change
			_, err := tx.Exec(ctx, `UPDATE call_participants SET session_id = $3 WHERE call_id=$1 AND user_id=$2`, c.id, c.guest, "S"+string(rune('a'+i)))
			return err
		})
		rejoin(t, s, c.id, c.guest) // already present: not a transition
	}
	if got := stintsFor(t, s, c.id, c.guest); len(got) != 1 {
		t.Fatalf("want 1 stint after repeated no-transition updates, got %+v", got)
	}
}

func TestStints_EndingTheCallForEveryoneClosesEveryOpenStint_MultipleParticipants(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	// the host-ends-for-all statement (calls.go): every present row gets left_at = now()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE call_participants SET left_at = now() WHERE call_id = $1 AND joined_at IS NOT NULL AND left_at IS NULL`, c.id)
		return err
	}); err != nil {
		t.Fatal(err)
	}
	for _, u := range []string{c.host, c.guest} {
		got := stintsFor(t, s, c.id, u)
		if len(got) != 1 || got[0].LeftAt == nil {
			t.Fatalf("user %s: want one closed stint, got %+v", u, got)
		}
	}
}

func TestStints_DeletingAPresentRosterRowClosesItsStint(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM call_participants WHERE call_id=$1 AND user_id=$2`, c.id, c.guest)
		return err
	})
	got := stintsFor(t, s, c.id, c.guest)
	if len(got) != 1 || got[0].LeftAt == nil {
		t.Fatalf("an open stint must not outlive its roster row: %+v", got)
	}
}

func TestStints_ACrossOrgGuestIsAttributedToTheirOwnOrg(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	guestOrg := uuid.Must(uuid.NewV7()).String()
	outsider := uuid.Must(uuid.NewV7()).String()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO call_participants (call_id, user_id, org_id, role, joined_at)
			VALUES ($1,$2,$3,'PARTICIPANT', now())`, c.id, outsider, guestOrg)
		return err
	}); err != nil {
		t.Fatal(err)
	}
	got := stintsFor(t, s, c.id, outsider)
	if len(got) != 1 || got[0].OrgID != guestOrg || got[0].CallOrgID != c.orgID {
		t.Fatalf("guest stint must carry the guest's org AND the host org: %+v (want %s / %s)", got, guestOrg, c.orgID)
	}
}

func TestStints_RLS_OnlyTheParticipantsOrTheHostingOrgSeeAStint_AndNoOneCanWriteOne(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	count := func(org string) int {
		var n int
		tx, err := s.pool.Begin(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer tx.Rollback(ctx)
		if _, err := tx.Exec(ctx, `SELECT set_config('app.org_id', $1, true)`, org); err != nil {
			t.Fatal(err)
		}
		if err := tx.QueryRow(ctx, `SELECT count(*) FROM call_participant_stints WHERE call_id = $1`, c.id).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	if n := count(c.orgID); n != 2 {
		t.Fatalf("hosting org should see both stints, saw %d", n)
	}
	if n := count(uuid.Must(uuid.NewV7()).String()); n != 0 {
		t.Fatalf("an unrelated org must see nothing, saw %d", n)
	}
	// a request-path write (no bypass) is refused by WITH CHECK
	tx, _ := s.pool.Begin(ctx)
	defer tx.Rollback(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.org_id', $1, true)`, c.orgID)
	if _, err := tx.Exec(ctx, `INSERT INTO call_participant_stints (call_id,user_id,org_id,call_org_id,joined_at) VALUES ($1,$2,$3,$3,now())`,
		c.id, uuid.Must(uuid.NewV7()).String(), c.orgID); err == nil {
		t.Fatal("inserting a stint without the system bypass must be refused")
	}
}

func TestListCallStints_PagesByCursorWithoutLossOrDuplicates_AndResendsAClosedStint(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	// The cursor starts BEFORE this test seeds anything: other tests churn presence on their
	// own calls and leave ledger rows behind, and a walk begun earlier would page through those.
	start := time.Now().Add(-time.Second)
	c := seedLiveCall(t, s, nil)
	cleanupStints(t, s, c.id)
	mine := func(rows []CallStint) (out []CallStint) {
		for _, r := range rows {
			if r.CallID == c.id {
				out = append(out, r)
			}
		}
		return
	}
	seen := map[string]bool{}
	var cur time.Time = start
	curID := "00000000-0000-0000-0000-000000000000"
	for i := 0; i < 20; i++ { // page size 1 forces a cursor hand-off between every row
		page, err := s.ListCallStints(ctx, cur, curID, 1)
		if err != nil {
			t.Fatal(err)
		}
		if len(page) == 0 {
			break
		}
		last := page[len(page)-1]
		cur, curID = last.UpdatedAt, last.ID
		for _, r := range mine(page) {
			if seen[r.ID] {
				t.Fatalf("stint %s delivered twice by one cursor walk", r.ID)
			}
			seen[r.ID] = true
		}
	}
	if len(seen) != 2 {
		t.Fatalf("a full walk must deliver both open stints exactly once, got %d", len(seen))
	}
	// the guest leaves: the CLOSED stint is a new revision after the cursor and must be re-sent
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, ""); err != nil {
		t.Fatal(err)
	}
	page, err := s.ListCallStints(ctx, cur, curID, 100)
	if err != nil {
		t.Fatal(err)
	}
	var closed *CallStint
	for _, r := range mine(page) {
		if r.UserID == c.guest {
			r := r
			closed = &r
		}
	}
	if closed == nil || closed.LeftAt == nil {
		t.Fatalf("the closed stint must be re-sent after the cursor, got %+v", page)
	}
}

func TestStints_OrgPurgeRemovesAnOrgsAttendance_OnBothSidesOfACrossOrgCall(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil) // hosted by c.orgID; host + guest present
	cleanupStints(t, s, c.id)
	guestOrg := uuid.Must(uuid.NewV7()).String()
	outsider := uuid.Must(uuid.NewV7()).String()
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO call_participants (call_id,user_id,org_id,role,joined_at) VALUES ($1,$2,$3,'PARTICIPANT',now())`, c.id, outsider, guestOrg)
		return err
	})
	if _, err := s.PurgeOrg(ctx, guestOrg); err != nil {
		t.Fatal(err)
	}
	if got := stintsFor(t, s, c.id, outsider); len(got) != 0 {
		t.Fatalf("the purged guest org's attendance must be gone: %+v", got)
	}
	if got := stintsFor(t, s, c.id, c.host); len(got) != 1 {
		t.Fatalf("the hosting org's own attendance must survive another org's purge: %+v", got)
	}
	if _, err := s.PurgeOrg(ctx, c.orgID); err != nil {
		t.Fatal(err)
	}
	if got := stintsFor(t, s, c.id, c.host); len(got) != 0 {
		t.Fatalf("purging the hosting org removes its stints: %+v", got)
	}
}

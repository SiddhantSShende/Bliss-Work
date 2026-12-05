package api

// The stint feed end to end: real rows, real trigger, the real HTTP handler. Opt-in like the
// store's DB tests (MESSAGING_TEST_DATABASE_URL, the least-privilege messaging_user role).
//
// With STINTS_GOLDEN_OUT=<path> it also records the response, which telemetry-svc's tests
// replay (services/telemetry-svc/tests/fixtures/messaging_stints_page.json) so its parser is
// checked against what this service REALLY sends rather than against a hand-written guess.

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/internal/store"
)

func TestInternalCallStints_RealFeed(t *testing.T) {
	url := os.Getenv("MESSAGING_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("MESSAGING_TEST_DATABASE_URL not set")
	}
	old := internalToken
	internalToken = "feed-test-token"
	t.Cleanup(func() { internalToken = old })
	ctx := context.Background()

	kek, err := crypto.NewDevKEKProvider("stints-feed-test-passphrase", []byte("0123456789abcdef"), 1)
	if err != nil {
		t.Fatal(err)
	}
	st, err := store.New(ctx, url, crypto.New(kek, time.Minute))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(st.Close)
	// This test reads the schema (calls, call_participant_stints and their trigger) but never created it: it only worked when another
	// package's tests had already migrated the same database, and failed with "relation ... does not exist" on a clean one. Migrate through
	// the production ledger (idempotent; safe if the schema is already there) instead of assuming test order.
	if err := st.Migrate(ctx); err != nil {
		t.Fatalf("migrate: %v", err)
	}

	conn, err := pgx.Connect(ctx, url)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close(ctx) })
	exec := func(sql string, args ...any) {
		t.Helper()
		tx, err := conn.Begin(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer tx.Rollback(ctx)
		if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`); err != nil {
			t.Fatal(err)
		}
		if _, err := tx.Exec(ctx, sql, args...); err != nil {
			t.Fatalf("%s: %v", sql, err)
		}
		if err := tx.Commit(ctx); err != nil {
			t.Fatal(err)
		}
	}

	host := uuid.Must(uuid.NewV7()).String()
	hostOrg := uuid.Must(uuid.NewV7()).String()
	guestOrg := uuid.Must(uuid.NewV7()).String()
	alice, bob := uuid.Must(uuid.NewV7()).String(), uuid.Must(uuid.NewV7()).String()
	call := uuid.Must(uuid.NewV7()).String()
	t.Cleanup(func() {
		exec(`DELETE FROM call_participant_stints WHERE call_id = $1`, call)
		exec(`DELETE FROM calls WHERE id = $1`, call)
	})
	cursor0 := time.Now().Add(-time.Second).UTC()

	exec(`INSERT INTO calls (id, org_id, kind, title, created_by, started_at, status)
	      VALUES ($1,$2,'MEETING','feed',$3, now(), 'LIVE')`, call, hostOrg, host)
	exec(`INSERT INTO call_participants (call_id,user_id,org_id,role) VALUES ($1,$2,$3,'HOST'),($1,$4,$3,'PARTICIPANT'),($1,$5,$6,'PARTICIPANT')`,
		call, host, hostOrg, alice, bob, guestOrg)
	// alice: in, out, back in (two stints, the first closed). bob (a cross-org guest): in and still there.
	join := `UPDATE call_participants SET joined_at = COALESCE(joined_at, now()), left_at = NULL WHERE call_id=$1 AND user_id=$2`
	exec(join, call, alice)
	time.Sleep(30 * time.Millisecond)
	exec(`UPDATE call_participants SET left_at = now() WHERE call_id=$1 AND user_id=$2`, call, alice)
	time.Sleep(30 * time.Millisecond)
	exec(join, call, alice)
	exec(join, call, bob)

	srv := &Server{store: st}
	get := func(token, query string) (*httptest.ResponseRecorder, internalStintsResp) {
		req := httptest.NewRequest(http.MethodGet, "/internal/calls/stints"+query, nil)
		if token != "" {
			req.Header.Set("X-Internal-Token", token)
		}
		w := httptest.NewRecorder()
		srv.internalCallStints(w, req)
		var body internalStintsResp
		_ = json.Unmarshal(w.Body.Bytes(), &body)
		return w, body
	}

	q := "?afterUpdatedAt=" + cursor0.Format(time.RFC3339Nano) + "&limit=100"
	if w, _ := get("", q); w.Code != http.StatusUnauthorized {
		t.Fatalf("no token: %d", w.Code)
	}
	w, body := get("feed-test-token", q)
	if w.Code != http.StatusOK {
		t.Fatalf("status %d: %s", w.Code, w.Body.String())
	}
	var mine []internalStint
	for _, s := range body.Stints {
		if s.CallID == call {
			mine = append(mine, s)
		}
	}
	// alice (closed + open) and bob (open) = 3. The host is on the roster but never joined, and
	// being on a roster is not being in the room, so the ledger has nothing for them.
	if len(mine) != 3 {
		t.Fatalf("want 3 stints for the call, got %d: %+v", len(mine), mine)
	}
	closedAlice, openAlice, bobOpen := 0, 0, 0
	for _, s := range mine {
		switch {
		case s.UserID == alice && s.LeftAt != nil:
			closedAlice++
		case s.UserID == alice && s.LeftAt == nil:
			openAlice++
		case s.UserID == bob:
			bobOpen++
			if s.OrgID != guestOrg || s.CallOrgID != hostOrg {
				t.Fatalf("a cross-org guest's stint carries the guest org and the host org: %+v", s)
			}
		}
	}
	if closedAlice != 1 || openAlice != 1 || bobOpen != 1 {
		t.Fatalf("rejoin must leave a closed AND an open stint; guest one open: %d/%d/%d", closedAlice, openAlice, bobOpen)
	}
	if body.HasMore || body.ServerNow.IsZero() || body.NextID == "" {
		t.Fatalf("page metadata wrong: %+v", body)
	}

	if out := os.Getenv("STINTS_GOLDEN_OUT"); out != "" {
		golden := map[string]any{"page": body, "users": map[string]string{"host": host, "alice": alice, "bob": bob},
			"orgs": map[string]string{"host": hostOrg, "guest": guestOrg}, "call": call}
		b, _ := json.MarshalIndent(golden, "", " ")
		if err := os.WriteFile(out, b, 0o644); err != nil {
			t.Fatal(err)
		}
	}
}

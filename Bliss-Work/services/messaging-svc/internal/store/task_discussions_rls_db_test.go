package store

// Migration 0052: task_discussions is behind the standard org_isolation policy.
//
// Runs against a real Postgres with RLS enforcing (opt-in via MESSAGING_TEST_DATABASE_URL; lifecycleStore refuses a
// SUPERUSER/BYPASSRLS role, for which every assertion below would be vacuous). See calls_lifecycle_db_test.go's header.
//
// What is covered: another tenant cannot read, update, delete or insert rows (the policy, not the query predicate, is what
// is under test, so the statements below deliberately carry NO org_id filter); no tenant context and a malformed one both
// fail closed; the transaction-local context does not leak to the next user of a pooled connection; the same tenant keeps
// full access through the real store API; the migration file is idempotent and its rollback file really restores the 0035
// state.

import (
	"context"
	"errors"
	"os"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/task-board/messaging-svc/migrations"
)

// seedDiscussionOrg creates an org with one DM discussion and one CHANNEL discussion through the real store API and
// returns the row ids plus the channel id.
func seedDiscussionOrg(t *testing.T, s *Store) (orgID, userID, dmRow, chRow, channelID string) {
	t.Helper()
	ctx := context.Background()
	orgID, userID, peer, channelID := newID(), newID(), newID(), newID()
	seedUser(t, s, orgID, userID, "owner", "Owner")
	seedUser(t, s, orgID, peer, "peer", "Peer")
	seedChannel(t, s, orgID, channelID, userID)

	dm, err := s.OpenTaskDiscussion(ctx, orgID, userID, newID(), &peer, nil)
	if err != nil {
		t.Fatalf("open DM discussion: %v", err)
	}
	ch, err := s.OpenTaskDiscussion(ctx, orgID, userID, newID(), nil, &channelID)
	if err != nil {
		t.Fatalf("open CHANNEL discussion: %v", err)
	}
	return orgID, userID, dm.ID, ch.ID, channelID
}

func countAs(t *testing.T, s *Store, orgID, where string, args ...any) int {
	t.Helper()
	ctx := context.Background()
	var n int
	if err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM task_discussions `+where, args...).Scan(&n)
	}); err != nil {
		t.Fatalf("count as org %s: %v", orgID, err)
	}
	return n
}

func countBypass(t *testing.T, s *Store, where string, args ...any) int {
	t.Helper()
	ctx := context.Background()
	var n int
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM task_discussions `+where, args...).Scan(&n)
	}); err != nil {
		t.Fatalf("count (bypass): %v", err)
	}
	return n
}

func pgCode(err error) string {
	var pe *pgconn.PgError
	if errors.As(err, &pe) {
		return pe.Code
	}
	return ""
}

func TestTaskDiscussionsRLSIsEnabledForcedAndHasExactlyOnePolicy(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	var enabled, forced bool
	var policies int
	if err := s.pool.QueryRow(ctx, `
		SELECT c.relrowsecurity, c.relforcerowsecurity,
		       (SELECT count(*) FROM pg_policies p WHERE p.schemaname = current_schema()
		           AND p.tablename = 'task_discussions' AND p.policyname = 'org_isolation')
		  FROM pg_class c WHERE c.oid = 'task_discussions'::regclass`).Scan(&enabled, &forced, &policies); err != nil {
		t.Fatalf("catalog: %v", err)
	}
	if !enabled || !forced || policies != 1 {
		t.Fatalf("task_discussions: enabled=%v forced=%v org_isolation policies=%d; want true, true, 1", enabled, forced, policies)
	}
}

// --- cross-tenant denial -------------------------------------------------------------------------------------------

func TestTaskDiscussionsAnotherTenantCannotReadRows(t *testing.T) {
	s := lifecycleStore(t)
	orgA, _, dmRow, chRow, _ := seedDiscussionOrg(t, s)
	orgB, _, _, _, _ := seedDiscussionOrg(t, s)

	// No org_id predicate anywhere: only the policy can hide org A's rows from org B.
	if n := countAs(t, s, orgB, `WHERE id = $1 OR id = $2`, dmRow, chRow); n != 0 {
		t.Fatalf("org B sees %d of org A's discussion rows by id; want 0", n)
	}
	if n := countAs(t, s, orgB, `WHERE org_id = $1`, orgA); n != 0 {
		t.Fatalf("org B sees %d rows stamped with org A's id; want 0", n)
	}
	// Org B sees exactly its own two rows in an unfiltered scan.
	if n := countAs(t, s, orgB, ``); n != 2 {
		t.Fatalf("org B unfiltered scan = %d rows, want exactly its own 2", n)
	}
}

func TestTaskDiscussionsAnotherTenantCannotUpdateOrDeleteRows(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	_, _, dmRow, chRow, _ := seedDiscussionOrg(t, s)
	orgB, _, _, _, _ := seedDiscussionOrg(t, s)

	err := s.withOrg(ctx, orgB, func(tx pgx.Tx) error {
		upd, err := tx.Exec(ctx, `UPDATE task_discussions SET created_by = created_by WHERE id = $1`, dmRow)
		if err != nil {
			return err
		}
		if upd.RowsAffected() != 0 {
			t.Errorf("org B updated %d of org A's rows; want 0", upd.RowsAffected())
		}
		del, err := tx.Exec(ctx, `DELETE FROM task_discussions WHERE id = $1 OR id = $2`, dmRow, chRow)
		if err != nil {
			return err
		}
		if del.RowsAffected() != 0 {
			t.Errorf("org B deleted %d of org A's rows; want 0", del.RowsAffected())
		}
		return nil
	})
	if err != nil {
		t.Fatalf("cross-tenant statements: %v", err)
	}
	if n := countBypass(t, s, `WHERE id = $1 OR id = $2`, dmRow, chRow); n != 2 {
		t.Fatalf("org A's rows after org B's attempted delete: %d present, want 2", n)
	}
}

func TestTaskDiscussionsAnotherTenantCannotInsertRowsStampedWithAForeignOrg(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgA, userA, _, _, channelA := seedDiscussionOrg(t, s)
	orgB, _, _, _, _ := seedDiscussionOrg(t, s)

	err := s.withOrg(ctx, orgB, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx,
			`INSERT INTO task_discussions (id, org_id, task_id, kind, channel_id, created_by)
			 VALUES ($1, $2, $3, 'CHANNEL', $4, $5)`,
			newID(), orgA, newID(), channelA, userA)
		return err
	})
	if pgCode(err) != "42501" { // insufficient_privilege: "new row violates row-level security policy"
		t.Fatalf("org B inserting a row stamped with org A: err=%v (code %q), want SQLSTATE 42501", err, pgCode(err))
	}
}

// --- the tenant context cannot be absent, empty or malformed and still return rows -----------------------------------

func TestTaskDiscussionsFailClosedWithoutOrMalformedContext(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	seedDiscussionOrg(t, s)

	// No context at all: a bare pooled connection must see nothing.
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT count(*) FROM task_discussions`).Scan(&n); err != nil {
		t.Fatalf("no-context count: %v", err)
	}
	if n != 0 {
		t.Fatalf("a query with no org context saw %d rows; want 0 (fail closed)", n)
	}

	// Empty context behaves like none.
	if err := pgxTx(ctx, s, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `SELECT set_config('app.org_id', '', true)`); err != nil {
			return err
		}
		return tx.QueryRow(ctx, `SELECT count(*) FROM task_discussions`).Scan(&n)
	}); err != nil || n != 0 {
		t.Fatalf("empty app.org_id: err=%v rows=%d; want no error and 0 rows", err, n)
	}

	// A malformed id must error, not widen access.
	err := pgxTx(ctx, s, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `SELECT set_config('app.org_id', 'not-a-uuid', true)`); err != nil {
			return err
		}
		return tx.QueryRow(ctx, `SELECT count(*) FROM task_discussions`).Scan(&n)
	})
	if err == nil {
		t.Fatalf("a malformed app.org_id returned %d rows without error; want an error", n)
	}
}

func TestTaskDiscussionsOrgContextDoesNotLeakToThePooledConnection(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgA, _, _, _, _ := seedDiscussionOrg(t, s)

	if n := countAs(t, s, orgA, ``); n != 2 {
		t.Fatalf("org A sees %d of its own rows, want 2", n)
	}
	// Many plain round trips so the pool hands back the connection that served org A.
	for i := 0; i < 20; i++ {
		var n int
		if err := s.pool.QueryRow(ctx, `SELECT count(*) FROM task_discussions`).Scan(&n); err != nil {
			t.Fatalf("follow-up query: %v", err)
		}
		if n != 0 {
			t.Fatalf("follow-up query %d saw %d rows: the previous org context leaked past its transaction", i, n)
		}
	}
}

// --- same-tenant access is unchanged -------------------------------------------------------------------------------

func TestTaskDiscussionsSameTenantKeepsFullAccessThroughTheStoreAPI(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID, userID, peer, channelID := newID(), newID(), newID(), newID()
	seedUser(t, s, orgID, userID, "owner", "Owner")
	seedUser(t, s, orgID, peer, "peer", "Peer")
	seedChannel(t, s, orgID, channelID, userID)
	taskDM, taskCh := newID(), newID()

	dm, err := s.OpenTaskDiscussion(ctx, orgID, userID, taskDM, &peer, nil)
	if err != nil {
		t.Fatalf("open DM: %v", err)
	}
	ch, err := s.OpenTaskDiscussion(ctx, orgID, userID, taskCh, nil, &channelID)
	if err != nil {
		t.Fatalf("open CHANNEL: %v", err)
	}
	again, err := s.OpenTaskDiscussion(ctx, orgID, userID, taskDM, &peer, nil)
	if err != nil || again.ID != dm.ID {
		t.Fatalf("re-open DM: id=%q err=%v, want the same row %q", again.ID, err, dm.ID)
	}

	got, err := s.BulkTaskDiscussions(ctx, orgID, userID, []string{taskDM, taskCh})
	if err != nil {
		t.Fatalf("bulk read: %v", err)
	}
	if len(got) != 2 {
		t.Fatalf("bulk read returned %d discussions, want 2 (dm=%s ch=%s)", len(got), dm.ID, ch.ID)
	}

	// Backfill path (UPDATE ... SET thread_id) goes through the first message of a DM discussion.
	if _, err := s.SendTaskDiscussionMessage(ctx, orgID, userID, taskDM, peer, "hello", newID(), ""); err != nil {
		t.Fatalf("send task discussion message: %v", err)
	}
	var threadID *string
	if err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT thread_id::text FROM task_discussions WHERE id = $1`, dm.ID).Scan(&threadID)
	}); err != nil || threadID == nil {
		t.Fatalf("thread_id backfill under RLS: err=%v thread=%v, want it set", err, threadID)
	}
}

func TestTaskDiscussionsRowsStillCascadeWhenTheirChannelIsDeleted(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID, _, _, chRow, channelID := seedDiscussionOrg(t, s)

	if err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `DELETE FROM channels WHERE id = $1`, channelID)
		return err
	}); err != nil {
		t.Fatalf("delete channel: %v", err)
	}
	if n := countBypass(t, s, `WHERE id = $1`, chRow); n != 0 {
		t.Fatalf("the channel's discussion row survived the channel's deletion (ON DELETE CASCADE broken by RLS?)")
	}
}

// --- migration file: idempotent; rollback restores the 0035 state -----------------------------------------------------

func TestMigration0052IsIdempotentAndItsRollbackRestoresThePreviousState(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	up, err := migrations.FS.ReadFile("0052_task_discussions_rls.sql")
	if err != nil {
		t.Fatalf("read embedded 0052: %v", err)
	}
	down, err := os.ReadFile("../../rollback/0052_task_discussions_rls_down.sql")
	if err != nil {
		t.Fatalf("read rollback file: %v", err)
	}

	state := func(tx pgx.Tx) (enabled, forced bool, policies int) {
		t.Helper()
		if err := tx.QueryRow(ctx, `
			SELECT c.relrowsecurity, c.relforcerowsecurity,
			       (SELECT count(*) FROM pg_policies p WHERE p.schemaname = current_schema()
			           AND p.tablename = 'task_discussions')
			  FROM pg_class c WHERE c.oid = 'task_discussions'::regclass`).Scan(&enabled, &forced, &policies); err != nil {
			t.Fatalf("state: %v", err)
		}
		return
	}

	// Everything happens inside one transaction that is rolled back, so the shared test database is left untouched.
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls', 'on', true)`); err != nil {
		t.Fatal(err)
	}

	// Re-running the up file any number of times changes nothing.
	for i := 0; i < 2; i++ {
		if _, err := tx.Exec(ctx, string(up)); err != nil {
			t.Fatalf("re-run of 0052 #%d: %v", i+1, err)
		}
	}
	if e, f, p := state(tx); !e || !f || p != 1 {
		t.Fatalf("after re-running 0052: enabled=%v forced=%v policies=%d; want true true 1", e, f, p)
	}

	// The rollback file removes exactly the policy and the flags (the ledger row it clears may not exist in a scratch DB).
	if _, err := tx.Exec(ctx, `CREATE TABLE IF NOT EXISTS schema_migrations (filename text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(down), "schema_migrations") {
		t.Fatalf("the rollback file must also clear the ledger row")
	}
	if _, err := tx.Exec(ctx, string(down)); err != nil {
		t.Fatalf("rollback file: %v", err)
	}
	if e, f, p := state(tx); e || f || p != 0 {
		t.Fatalf("after rollback: enabled=%v forced=%v policies=%d; want false false 0 (the 0035 state)", e, f, p)
	}

	// And the up file restores it again.
	if _, err := tx.Exec(ctx, string(up)); err != nil {
		t.Fatalf("re-apply after rollback: %v", err)
	}
	if e, f, p := state(tx); !e || !f || p != 1 {
		t.Fatalf("after re-apply: enabled=%v forced=%v policies=%d; want true true 1", e, f, p)
	}
}

// pgxTx runs fn in a transaction on the store's pool WITHOUT binding any org context.
func pgxTx(ctx context.Context, s *Store, fn func(pgx.Tx) error) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err := fn(tx); err != nil {
		return err
	}
	return tx.Commit(ctx)
}

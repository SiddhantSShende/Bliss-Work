package store

// Migration 0049 (call_participants.sfu_missing_since) against a PRODUCTION-LIKE SNAPSHOT, through the real
// Store.Migrate, as the real service role (no SUPERUSER, no BYPASSRLS).
//
// Opt-in: it needs a database that already carries the production schema up to 0048 and a populated
// schema_migrations ledger. Skipped (loudly) otherwise:
//
//	MESSAGING_SNAPSHOT_DATABASE_URL='postgres://messaging_user:…@host/messagingdb' \
//	  go test ./internal/store/ -run TestMigrate0049Snapshot -v
//
// scripts/… are not involved: a snapshot is produced with pg_dump (schema + call tables + ledger) from a
// read-only session, restored into an isolated container, and thrown away. See
// docs/architecture/meeting-lifecycle.md (Rollout of migration 0049 section).
//
// What it pins down, in order: the lock behaviour BEFORE the migration (a competing lock makes the ALTER
// fail fast instead of queuing every join/leave behind it, and rolls back cleanly), the schema AFTER
// (additive, nullable, no default, existing rows untouched), the ledger (checksum of the embedded file),
// idempotency, and that nothing else about the table changed (indexes, forced RLS, policy, trigger,
// grants) — the things a careless ALTER could disturb.

import (
	"context"
	"crypto/sha256"
	"fmt"
	"os"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/migrations"
)

type tableShape struct {
	rows       int
	indexes    []string
	policies   []string
	trigger    string
	forcedRLS  bool
	rlsEnabled bool
	owner      string
	grants     []string
}

func readShape(t *testing.T, ctx context.Context, pool *pgxpool.Pool) tableShape {
	t.Helper()
	var sh tableShape
	q := func(sql string, dst ...any) {
		if err := pool.QueryRow(ctx, sql).Scan(dst...); err != nil {
			t.Fatalf("%s: %v", sql, err)
		}
	}
	list := func(sql string) []string {
		rows, err := pool.Query(ctx, sql)
		if err != nil {
			t.Fatalf("%s: %v", sql, err)
		}
		defer rows.Close()
		var out []string
		for rows.Next() {
			var s string
			if err := rows.Scan(&s); err != nil {
				t.Fatal(err)
			}
			out = append(out, s)
		}
		sort.Strings(out)
		return out
	}
	// RLS is FORCED on this table, so even a count needs the system bypass the service itself uses.
	tx, err := pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck
	if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`); err != nil {
		t.Fatal(err)
	}
	if err := tx.QueryRow(ctx, `SELECT count(*) FROM call_participants`).Scan(&sh.rows); err != nil {
		t.Fatal(err)
	}
	q(`SELECT relforcerowsecurity, relrowsecurity, relowner::regrole::text FROM pg_class WHERE relname='call_participants'`, &sh.forcedRLS, &sh.rlsEnabled, &sh.owner)
	sh.indexes = list(`SELECT indexdef FROM pg_indexes WHERE tablename='call_participants'`)
	sh.policies = list(`SELECT policyname||' '||cmd||' '||coalesce(qual,'')||' '||coalesce(with_check,'') FROM pg_policies WHERE tablename='call_participants'`)
	q(`SELECT string_agg(pg_get_triggerdef(oid), ';') FROM pg_trigger WHERE tgrelid='call_participants'::regclass AND NOT tgisinternal`, &sh.trigger)
	sh.grants = list(`SELECT grantee||' '||privilege_type FROM information_schema.role_table_grants WHERE table_name='call_participants'`)
	return sh
}

func columnExists(t *testing.T, ctx context.Context, pool *pgxpool.Pool) bool {
	t.Helper()
	var n int
	if err := pool.QueryRow(ctx, `SELECT count(*) FROM information_schema.columns WHERE table_name='call_participants' AND column_name='sfu_missing_since'`).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n == 1
}

func TestMigrate0049Snapshot(t *testing.T) {
	url := os.Getenv("MESSAGING_SNAPSHOT_DATABASE_URL")
	if url == "" {
		t.Skip("MESSAGING_SNAPSHOT_DATABASE_URL not set; see the header of this file")
	}
	ctx := context.Background()
	kek, err := crypto.NewDevKEKProvider("snapshot-test-passphrase", []byte("0123456789abcdef"), 1)
	if err != nil {
		t.Fatal(err)
	}
	s, err := New(ctx, url, crypto.New(kek, time.Minute))
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	t.Cleanup(s.Close)

	// The service role must be the unprivileged one production uses; anything else proves nothing about permissions or RLS.
	var privileged bool
	if err := s.pool.QueryRow(ctx, `SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = current_user`).Scan(&privileged); err != nil || privileged {
		t.Fatalf("the snapshot URL must connect as the unprivileged service role (privileged=%v err=%v)", privileged, err)
	}

	// ── precondition: this really is a production-shaped database at 0048, without the column ──────────────
	var latest string
	if err := s.pool.QueryRow(ctx, `SELECT max(filename) FROM schema_migrations`).Scan(&latest); err != nil {
		t.Fatalf("no schema_migrations ledger: %v — this is not a production snapshot", err)
	}
	if latest != "0048_call_ending_warning.sql" {
		t.Fatalf("snapshot ledger ends at %s, want 0048_call_ending_warning.sql", latest)
	}
	if columnExists(t, ctx, s.pool) {
		t.Fatal("the snapshot already has sfu_missing_since; start from a pristine snapshot")
	}
	before := readShape(t, ctx, s.pool)
	if before.rows < 100 {
		t.Fatalf("only %d call_participants rows: not production-like", before.rows)
	}
	t.Logf("snapshot: %d call_participants rows, %d indexes, forcedRLS=%v, owner=%s", before.rows, len(before.indexes), before.forcedRLS, before.owner)

	// ── lock behaviour: a competing lock must make the ALTER FAIL FAST, not queue the hottest table ────────
	holder, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := holder.Exec(ctx, `LOCK TABLE call_participants IN ACCESS SHARE MODE`); err != nil { // conflicts with ACCESS EXCLUSIVE
		t.Fatal(err)
	}
	started := time.Now()
	migErr := s.Migrate(ctx)
	waited := time.Since(started)
	if migErr == nil {
		t.Fatal("Migrate succeeded while another transaction held a lock that conflicts with the ALTER — lock_timeout is not in effect")
	}
	if !strings.Contains(migErr.Error(), "lock timeout") && !strings.Contains(migErr.Error(), "55P03") {
		t.Fatalf("Migrate failed, but not with a lock timeout: %v", migErr)
	}
	if waited > 6*time.Second {
		t.Fatalf("the ALTER waited %v for the lock; it must give up within lock_timeout (3s)", waited)
	}
	t.Logf("with a conflicting lock held, Migrate failed fast after %v: %v", waited.Round(10*time.Millisecond), migErr)
	if columnExists(t, ctx, s.pool) {
		t.Fatal("the failed migration left the column behind — it was not rolled back as one transaction")
	}
	var recorded int
	if err := s.pool.QueryRow(ctx, `SELECT count(*) FROM schema_migrations WHERE filename LIKE '0049%'`).Scan(&recorded); err != nil || recorded != 0 {
		t.Fatalf("the failed migration was recorded in the ledger (%d, %v)", recorded, err)
	}
	if err := holder.Rollback(ctx); err != nil {
		t.Fatal(err)
	}

	// ── the real migration ──────────────────────────────────────────────────────────────────────────────
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("Migrate on the snapshot: %v", err)
	}
	var (
		dataType, nullable string
		dflt               *string
	)
	if err := s.pool.QueryRow(ctx, `SELECT data_type, is_nullable, column_default FROM information_schema.columns WHERE table_name='call_participants' AND column_name='sfu_missing_since'`).Scan(&dataType, &nullable, &dflt); err != nil {
		t.Fatalf("the column is not there after Migrate: %v", err)
	}
	if dataType != "timestamp with time zone" || nullable != "YES" || dflt != nil {
		t.Fatalf("column is %s nullable=%s default=%v, want timestamptz NULLable with no default (additive)", dataType, nullable, dflt)
	}

	after := readShape(t, ctx, s.pool)
	if after.rows != before.rows {
		t.Fatalf("row count changed %d → %d", before.rows, after.rows)
	}
	for name, pair := range map[string][2]any{
		"indexes":     {before.indexes, after.indexes},
		"policies":    {before.policies, after.policies},
		"grants":      {before.grants, after.grants},
		"trigger":     {before.trigger, after.trigger},
		"forced RLS":  {before.forcedRLS, after.forcedRLS},
		"RLS enabled": {before.rlsEnabled, after.rlsEnabled},
		"owner":       {before.owner, after.owner},
	} {
		if fmt.Sprint(pair[0]) != fmt.Sprint(pair[1]) {
			t.Errorf("%s changed:\n  before %v\n  after  %v", name, pair[0], pair[1])
		}
	}

	// Existing production records: untouched, and every one reads NULL (= "no absence observed").
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck
	if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`); err != nil {
		t.Fatal(err)
	}
	var nonNull int
	if err := tx.QueryRow(ctx, `SELECT count(*) FROM call_participants WHERE sfu_missing_since IS NOT NULL`).Scan(&nonNull); err != nil || nonNull != 0 {
		t.Fatalf("%d existing rows have a non-NULL marker (%v)", nonNull, err)
	}
	// The service role can write the new column (table-level grants cover it) under forced RLS with the bypass the service uses.
	if ct, err := tx.Exec(ctx, `UPDATE call_participants SET sfu_missing_since = now() WHERE ctid = (SELECT ctid FROM call_participants LIMIT 1)`); err != nil || ct.RowsAffected() != 1 {
		t.Fatalf("the service role cannot update the new column: rows=%v err=%v", ct.RowsAffected(), err)
	}
	// ...and the stints trigger does not mistake a marker update for a presence change.
	var stintsBefore, stintsAfter int
	_ = tx.QueryRow(ctx, `SELECT count(*) FROM call_participant_stints`).Scan(&stintsBefore)
	if _, err := tx.Exec(ctx, `UPDATE call_participants SET sfu_missing_since = now() WHERE joined_at IS NOT NULL AND left_at IS NULL`); err != nil {
		t.Fatal(err)
	}
	_ = tx.QueryRow(ctx, `SELECT count(*) FROM call_participant_stints`).Scan(&stintsAfter)
	if stintsAfter != stintsBefore {
		t.Fatalf("marking rows absent created/closed attendance stints (%d → %d)", stintsBefore, stintsAfter)
	}
	_ = tx.Rollback(ctx)

	// ── ledger and idempotency ──────────────────────────────────────────────────────────────────────────
	want := fmt.Sprintf("%x", sha256.Sum256(mustRead(t, "0049_call_participant_sfu_missing.sql")))
	var got string
	var appliedAt time.Time
	if err := s.pool.QueryRow(ctx, `SELECT checksum, applied_at FROM schema_migrations WHERE filename='0049_call_participant_sfu_missing.sql'`).Scan(&got, &appliedAt); err != nil {
		t.Fatalf("0049 is not in the ledger: %v", err)
	}
	if got != want {
		t.Fatalf("ledger checksum %s != sha256 of the embedded file %s", got, want)
	}
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("second Migrate: %v", err)
	}
	var again time.Time
	_ = s.pool.QueryRow(ctx, `SELECT applied_at FROM schema_migrations WHERE filename='0049_call_participant_sfu_missing.sql'`).Scan(&again)
	if !again.Equal(appliedAt) {
		t.Fatal("a second Migrate re-applied 0049")
	}
	var total int
	_ = s.pool.QueryRow(ctx, `SELECT count(*) FROM schema_migrations`).Scan(&total)
	t.Logf("ledger now has %d entries; 0049 checksum %s…", total, got[:12])

	// ── what the reconciler will actually run, on production-sized data ────────────────────────────────
	var planCost string
	rows, err := s.pool.Query(ctx, `EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT c.id FROM calls c
		WHERE c.status = 'LIVE' AND EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id
		  AND p.joined_at IS NOT NULL AND p.left_at IS NULL AND p.session_id IS NOT NULL) ORDER BY c.id LIMIT 200`)
	if err == nil {
		for rows.Next() {
			var line string
			_ = rows.Scan(&line)
			planCost += line + "\n"
		}
		rows.Close()
		t.Logf("ReconcileCandidates plan on the snapshot (RLS-forced table, no bypass, so rows are filtered by policy):\n%s", planCost)
	}
}

func mustRead(t *testing.T, name string) []byte {
	t.Helper()
	b, err := migrations.FS.ReadFile(name)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// The other order: the Rust runner applied 0049 first (MESSAGING_SNAPSHOT_APPLIED_DATABASE_URL points at a snapshot it has already
// migrated). The Go runner must accept that ledger — same checksum, nothing to apply, no error — or the first Go replica to boot after
// a mixed rollout would refuse to start ("checksum changed after it was applied").
func TestMigrate0049LedgerWrittenByTheRustRunnerIsAcceptedByGo(t *testing.T) {
	url := os.Getenv("MESSAGING_SNAPSHOT_APPLIED_DATABASE_URL")
	if url == "" {
		t.Skip("MESSAGING_SNAPSHOT_APPLIED_DATABASE_URL not set; see the header of this file")
	}
	ctx := context.Background()
	kek, err := crypto.NewDevKEKProvider("snapshot-test-passphrase", []byte("0123456789abcdef"), 1)
	if err != nil {
		t.Fatal(err)
	}
	s, err := New(ctx, url, crypto.New(kek, time.Minute))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.Close)
	var rustSum string
	var rustAt time.Time
	if err := s.pool.QueryRow(ctx, `SELECT checksum, applied_at FROM schema_migrations WHERE filename='0049_call_participant_sfu_missing.sql'`).Scan(&rustSum, &rustAt); err != nil {
		t.Fatalf("the Rust runner did not record 0049: %v", err)
	}
	if want := fmt.Sprintf("%x", sha256.Sum256(mustRead(t, "0049_call_participant_sfu_missing.sql"))); rustSum != want {
		t.Fatalf("Rust recorded checksum %s, Go computes %s: the two runners disagree about 0049", rustSum, want)
	}
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("Go refused a ledger the Rust runner wrote: %v", err)
	}
	var after time.Time
	_ = s.pool.QueryRow(ctx, `SELECT applied_at FROM schema_migrations WHERE filename='0049_call_participant_sfu_missing.sql'`).Scan(&after)
	if !after.Equal(rustAt) {
		t.Fatal("Go re-applied 0049 over the Rust runner's ledger entry")
	}
	if !columnExists(t, ctx, s.pool) {
		t.Fatal("the column is missing although the ledger says 0049 is applied")
	}
}

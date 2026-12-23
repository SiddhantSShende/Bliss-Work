package store

// PurgeOrg's completeness and "a deleted org stays deleted" guarantees, against a real Postgres.
// Opt-in via MESSAGING_TEST_DATABASE_URL; see calls_lifecycle_db_test.go for the harness.

import (
	"context"
	"errors"
	"sort"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// orgPurgeSpecial are the org-scoped tables PurgeOrg deletes by a custom predicate, before the main loop.
var orgPurgeSpecial = map[string]bool{"call_participants": true, "call_participant_stints": true}

// TestEveryOrgScopedTableIsPurged is the drift guard: a table added by a later migration with an org_id column
// that nobody added to orgPurgeTables would silently outlive its organization.
func TestEveryOrgScopedTableIsPurged(t *testing.T) {
	s := lifecycleStore(t)
	var tables []string
	if err := s.withBypass(context.Background(), func(tx pgx.Tx) error {
		rows, err := tx.Query(context.Background(), `
			SELECT c.relname FROM pg_class c
			  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'org_id' AND NOT a.attisdropped
			 WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition
			   AND c.relnamespace = current_schema()::regnamespace AND c.relname <> 'purged_orgs'`)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var name string
			if err := rows.Scan(&name); err != nil {
				return err
			}
			tables = append(tables, name)
		}
		return rows.Err()
	}); err != nil {
		t.Fatalf("list org-scoped tables: %v", err)
	}
	listed := map[string]bool{}
	for _, name := range orgPurgeTables {
		listed[name] = true
	}
	var missing []string
	for _, name := range tables {
		if !listed[name] && !orgPurgeSpecial[name] {
			missing = append(missing, name)
		}
	}
	sort.Strings(missing)
	if len(missing) > 0 {
		t.Fatalf("org-scoped tables not purged by org.deleted (they outlive their organization): %v", missing)
	}
}

func sqlState(err error) string {
	var pgErr *pgconn.PgError
	if errors.As(err, &pgErr) {
		return pgErr.Code
	}
	return ""
}

// TestPurgedOrgCannotBeRecreatedAndOutboxIsScrubbed: after PurgeOrg a late write is refused with 23514 (which the
// consumers classify PERMANENT, so a delayed event is skipped), another org is unaffected, the org's queued
// events are gone, and a second PurgeOrg is a harmless no-op.
func TestPurgedOrgCannotBeRecreatedAndOutboxIsScrubbed(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	gone, other := uuid.NewString(), uuid.NewString()

	seedCall(t, s, gone)
	seedCall(t, s, other)
	for _, org := range []string{gone, other} {
		if err := s.withBypass(ctx, func(tx pgx.Tx) error {
			_, err := tx.Exec(ctx, `INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, 'messaging.events', $2, jsonb_build_object('type', 'message.created', 'orgId', $3::text))`,
				uuid.NewString(), org, org)
			return err
		}); err != nil {
			t.Fatalf("seed outbox: %v", err)
		}
	}

	deleted, err := s.PurgeOrg(ctx, gone)
	if err != nil {
		t.Fatalf("PurgeOrg: %v", err)
	}
	if deleted["calls"] != 1 || deleted["outbox"] != 1 {
		t.Fatalf("expected the call and the outbox row to be purged, got %v", deleted)
	}

	// A late write for the purged org: refused with a permanent error class.
	err = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, e := tx.Exec(ctx, `INSERT INTO calls (id, org_id, kind, created_by, status) VALUES ($1, $2, 'MEETING', $3, 'SCHEDULED')`,
			uuid.NewString(), gone, uuid.NewString())
		return e
	})
	if sqlState(err) != "23514" {
		t.Fatalf("a write for a purged org must fail with 23514, got %v", err)
	}
	// The same shape of write for another org is fine.
	seedCall(t, s, other)

	var remaining int
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM outbox WHERE payload->>'orgId' = $1`, other).Scan(&remaining)
	}); err != nil || remaining != 1 {
		t.Fatalf("the other org's outbox row must be untouched: n=%d err=%v", remaining, err)
	}

	again, err := s.PurgeOrg(ctx, gone)
	if err != nil || len(again) != 0 {
		t.Fatalf("a redelivered purge must be a no-op: %v %v", again, err)
	}
}

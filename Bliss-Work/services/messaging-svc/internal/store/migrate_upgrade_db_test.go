package store

// Dress rehearsal for deploying migrations 0040-0042: the schema as production has
// it (0001-0039 applied and recorded), filled with the awkward outbox rows the
// recovery migration exists for, then upgraded through the REAL Store.Migrate
// path — one transaction, advisory lock, ledger — and upgraded again.
//
// Runs in its own schema so it cannot disturb the other tests' tables.

import (
	"context"
	"crypto/sha256"
	"fmt"
	"os"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/migrations"
)

func TestMigrate_UpgradeFromProductionSchema_0039_To_0042(t *testing.T) {
	base := os.Getenv("MESSAGING_TEST_DATABASE_URL")
	if base == "" {
		t.Skip("MESSAGING_TEST_DATABASE_URL not set; see calls_lifecycle_db_test.go")
	}
	ctx := context.Background()
	schema := "rehearsal_" + strings.ReplaceAll(uuid.NewString()[:8], "-", "")

	admin, err := pgx.Connect(ctx, base)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	t.Cleanup(func() {
		_, _ = admin.Exec(context.Background(), `DROP SCHEMA IF EXISTS `+schema+` CASCADE`)
		_ = admin.Close(context.Background())
	})
	if _, err := admin.Exec(ctx, `CREATE SCHEMA `+schema); err != nil {
		t.Fatalf("create schema: %v", err)
	}

	sep := "?"
	if strings.Contains(base, "?") {
		sep = "&"
	}
	kek, err := crypto.NewDevKEKProvider("rehearsal-passphrase", []byte("0123456789abcdef"), 1)
	if err != nil {
		t.Fatal(err)
	}
	s, err := New(ctx, base+sep+"search_path="+schema, crypto.New(kek, time.Minute))
	if err != nil {
		t.Fatalf("connect (schema %s): %v", schema, err)
	}
	t.Cleanup(s.Close)

	// ── Production's state: everything before 0040 applied and recorded. ──
	entries, _ := migrations.FS.ReadDir(".")
	var names []string
	for _, e := range entries {
		if !e.IsDir() && strings.HasSuffix(e.Name(), ".sql") {
			names = append(names, e.Name())
		}
	}
	sort.Strings(names)
	if _, err := s.pool.Exec(ctx, `
		CREATE TABLE IF NOT EXISTS schema_migrations (
			filename text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`); err != nil {
		t.Fatal(err)
	}
	for _, name := range names {
		if name >= "0040_" {
			continue
		}
		body, _ := migrations.FS.ReadFile(name)
		tx, err := s.pool.Begin(ctx)
		if err != nil {
			t.Fatal(err)
		}
		_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls', 'on', true)`)
		if _, err := tx.Exec(ctx, string(body)); err != nil {
			_ = tx.Rollback(ctx)
			t.Fatalf("apply %s: %v", name, err)
		}
		_, _ = tx.Exec(ctx, `INSERT INTO schema_migrations (filename, checksum) VALUES ($1, $2)`,
			name, fmt.Sprintf("%x", sha256.Sum256(body)))
		if err := tx.Commit(ctx); err != nil {
			t.Fatal(err)
		}
	}

	// The outbox as it stands before 0042: no next_attempt_at yet.
	var hasCol bool
	_ = s.pool.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM information_schema.columns
		WHERE table_schema = current_schema() AND table_name = 'outbox' AND column_name = 'next_attempt_at')`).Scan(&hasCol)
	if hasCol {
		t.Fatal("setup: next_attempt_at already exists before 0042")
	}
	ins := func(label string, payload []byte, deadLettered bool) string {
		id := uuid.Must(uuid.NewV7()).String()
		q := `INSERT INTO outbox (id, topic, kafka_key, payload, publish_attempts, dead_lettered_at, publish_error)
		      VALUES ($1, $2, 'k', $3, 600, NULL, NULL)`
		if deadLettered {
			q = `INSERT INTO outbox (id, topic, kafka_key, payload, publish_attempts, dead_lettered_at, publish_error)
			     VALUES ($1, $2, 'k', $3, 600, now(), 'quarantined by the 600-attempt cap')`
		}
		if _, err := s.pool.Exec(ctx, q, id, events.TopicMessaging, payload); err != nil {
			t.Fatalf("seed %s: %v", label, err)
		}
		return id
	}
	recoverable := ins("recoverable", []byte(`{"eventId":"r"}`), true)
	oversized := ins("oversized", []byte(`"`+strings.Repeat("x", events.MaxPayloadBytes)+`"`), true)
	pending := ins("pending", []byte(`{"eventId":"p"}`), false)

	// ── The upgrade, through the real path. ──
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("Migrate (0039 → 0042): %v", err)
	}

	state := func(id string) (dead bool, attempts int) {
		if err := s.pool.QueryRow(ctx,
			`SELECT dead_lettered_at IS NOT NULL, publish_attempts FROM outbox WHERE id = $1`, id).Scan(&dead, &attempts); err != nil {
			t.Fatalf("read %s: %v", id, err)
		}
		return
	}
	if dead, attempts := state(recoverable); dead || attempts != 0 {
		t.Errorf("0040 did not release the recoverable row: dead=%v attempts=%d", dead, attempts)
	}
	if dead, _ := state(oversized); !dead {
		t.Error("0040 released an event Kafka cannot accept")
	}
	if dead, attempts := state(pending); dead || attempts != 600 {
		t.Errorf("0040 touched a row it must leave alone: dead=%v attempts=%d", dead, attempts)
	}

	// 0041: the quarantine table exists, is org-isolated and FORCEd.
	var rls, force bool
	if err := s.pool.QueryRow(ctx, `SELECT relrowsecurity, relforcerowsecurity FROM pg_class
		WHERE oid = 'consumer_dead_letters'::regclass`).Scan(&rls, &force); err != nil || !rls || !force {
		t.Errorf("consumer_dead_letters RLS enabled=%v forced=%v err=%v", rls, force, err)
	}
	var pol int
	_ = s.pool.QueryRow(ctx, `SELECT count(*) FROM pg_policies WHERE schemaname = current_schema()
		AND tablename = 'consumer_dead_letters' AND policyname = 'org_isolation'`).Scan(&pol)
	if pol != 1 {
		t.Errorf("org_isolation policies on consumer_dead_letters = %d, want 1", pol)
	}

	// 0042: column + trigger; and the rows queued before it are eligible (NULL).
	var eligible bool
	if err := s.pool.QueryRow(ctx, `SELECT next_attempt_at IS NULL FROM outbox WHERE id = $1`, pending).Scan(&eligible); err != nil || !eligible {
		t.Errorf("pre-existing pending row not eligible after 0042: %v %v", eligible, err)
	}
	// 0043: rows queued before it start with no per-row rejections.
	var rejections int
	if err := s.pool.QueryRow(ctx, `SELECT row_rejections FROM outbox WHERE id = $1`, pending).Scan(&rejections); err != nil || rejections != 0 {
		t.Errorf("pre-existing pending row after 0043: row_rejections=%d err=%v, want 0", rejections, err)
	}
	var trg int
	_ = s.pool.QueryRow(ctx, `SELECT count(*) FROM pg_trigger WHERE tgname = 'outbox_wake_after_insert' AND tgrelid = 'outbox'::regclass AND NOT tgisinternal`).Scan(&trg)
	if trg != 1 {
		t.Errorf("outbox wake trigger count = %d, want 1", trg)
	}

	// The PREVIOUS application version, still running during a rolling deploy,
	// inserts and claims with SQL that knows nothing of the new column.
	if _, err := s.pool.Exec(ctx, `INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, 'k', '{}')`,
		uuid.Must(uuid.NewV7()).String(), events.TopicMessaging); err != nil {
		t.Errorf("old-version INSERT broke on the new schema: %v", err)
	}
	if _, err := s.pool.Exec(ctx, `SELECT id, topic, kafka_key, payload FROM outbox
		WHERE published_at IS NULL AND dead_lettered_at IS NULL ORDER BY created_at LIMIT 5`); err != nil {
		t.Errorf("old-version claim query broke on the new schema: %v", err)
	}

	// ── Boots again: nothing re-runs, nothing changes. ──
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("second Migrate: %v", err)
	}
	if dead, _ := state(oversized); !dead {
		t.Error("second boot released the oversized row")
	}
	var ledger int
	_ = s.pool.QueryRow(ctx, `SELECT count(*) FROM schema_migrations WHERE filename >= '0040_' AND filename < '0044_'`).Scan(&ledger)
	if ledger != 4 {
		t.Errorf("ledger records %d of 0040-0043, want 4", ledger)
	}
}

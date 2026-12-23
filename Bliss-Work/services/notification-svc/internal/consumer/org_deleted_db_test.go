package consumer

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"os"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/task-board/notification-svc/internal/db"
	"github.com/task-board/notification-svc/internal/events"
)

// Organization deletion (auth-svc org.deleted): every notification, device token and outbox row of the org is
// erased (published or not); the org is tombstoned so a late write is refused with 23514 (a PERMANENT error class);
// another org is untouched; a redelivery is harmless; and every org-scoped table in the schema is covered.
func TestOrgDeleted_ErasesEverythingTombstonesAndLeavesOthers(t *testing.T) {
	dsn := os.Getenv("NOTIFICATION_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("NOTIFICATION_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	pool, err := db.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()
	if err := db.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}
	c := &Consumer{pool: pool, log: slog.New(slog.NewTextHandler(io.Discard, nil))}

	gone, kept := uuid.NewString(), uuid.NewString()
	for _, org := range []string{gone, kept} {
		user := uuid.NewString()
		if _, err := pool.Exec(ctx, `INSERT INTO notifications (id, org_id, recipient_id, kind, text) VALUES ($1,$2,$3,'task.assigned','x')`,
			uuid.NewString(), org, user); err != nil {
			t.Fatal(err)
		}
		if _, err := pool.Exec(ctx, `INSERT INTO device_tokens (id, org_id, user_id, device_id, token) VALUES ($1,$2,$3,'dev',$4)`,
			uuid.NewString(), org, user, "tok-"+uuid.NewString()); err != nil {
			t.Fatal(err)
		}
		// one unpublished and one already-published outbox row
		for _, published := range []bool{false, true} {
			q := `INSERT INTO outbox (id, topic, kafka_key, payload, org_id) VALUES ($1,'notification.events.v1',$2,'{}'::jsonb,$3)`
			if published {
				q = `INSERT INTO outbox (id, topic, kafka_key, payload, org_id, published_at) VALUES ($1,'notification.events.v1',$2,'{}'::jsonb,$3, now())`
			}
			if _, err := pool.Exec(ctx, q, uuid.NewString(), user, org); err != nil {
				t.Fatal(err)
			}
		}
	}
	count := func(table, org string) int {
		var n int
		if err := pool.QueryRow(ctx, `SELECT count(*) FROM `+table+` WHERE org_id = $1`, org).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	payload, _ := json.Marshal(map[string]string{"type": events.TypeOrgDeleted, "eventId": uuid.NewString(), "orgId": gone})
	run := func() {
		tx, err := pool.Begin(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if err := c.handle(ctx, tx, payload); err != nil {
			t.Fatalf("handle: %v", err)
		}
		if err := tx.Commit(ctx); err != nil {
			t.Fatal(err)
		}
	}
	run()
	run() // redelivery

	for _, table := range []string{"notifications", "device_tokens", "outbox"} {
		if n := count(table, gone); n != 0 {
			t.Fatalf("%s rows left for the deleted org: %d", table, n)
		}
	}
	if count("notifications", kept) != 1 || count("device_tokens", kept) != 1 || count("outbox", kept) != 2 {
		t.Fatal("another organization's rows were touched")
	}

	// A late write for the deleted org (e.g. a delayed task event) is refused with a permanent error class.
	_, err = pool.Exec(ctx, `INSERT INTO notifications (id, org_id, recipient_id, kind, text) VALUES ($1,$2,$3,'task.assigned','x')`,
		uuid.NewString(), gone, uuid.NewString())
	var pgErr *pgconn.PgError
	if !errors.As(err, &pgErr) || pgErr.Code != "23514" {
		t.Fatalf("a write for a deleted org must fail with 23514, got %v", err)
	}

	// Drift guard: every org-scoped table in the schema is one this purge covers.
	rows, err := pool.Query(ctx, `
		SELECT c.relname FROM pg_class c
		  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'org_id' AND NOT a.attisdropped
		 WHERE c.relkind IN ('r','p') AND NOT c.relispartition
		   AND c.relnamespace = current_schema()::regnamespace AND c.relname <> 'purged_orgs'`)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	covered := map[string]bool{"notifications": true, "device_tokens": true, "outbox": true}
	for rows.Next() {
		var name string
		if err := rows.Scan(&name); err != nil {
			t.Fatal(err)
		}
		if !covered[name] {
			t.Errorf("org-scoped table %q is not purged by org.deleted", name)
		}
	}
}

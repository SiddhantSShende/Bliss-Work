package consumer

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"os"
	"testing"

	"github.com/google/uuid"
	"github.com/task-board/notification-svc/internal/db"
	"github.com/task-board/notification-svc/internal/events"
)

// Account deletion (auth-svc user.anonymised): device tokens and the person's own inbox are erased; other people's
// rows and the person's other workspaces' inboxes are untouched; a redelivery is harmless.
func TestUserAnonymised_ErasesDeviceTokensAndOwnInboxOnly(t *testing.T) {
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

	user, other := uuid.NewString(), uuid.NewString()
	orgA, orgB := uuid.NewString(), uuid.NewString()
	ins := func(org, recipient string) {
		if _, err := pool.Exec(ctx, `INSERT INTO notifications (id, org_id, recipient_id, kind, text) VALUES ($1,$2,$3,'task.assigned','x')`,
			uuid.NewString(), org, recipient); err != nil {
			t.Fatal(err)
		}
	}
	ins(orgA, user)
	ins(orgA, user)
	ins(orgB, user) // the same person's other workspace: that membership's own event erases it
	ins(orgA, other)
	for i, who := range []string{user, user, other} {
		if _, err := pool.Exec(ctx, `INSERT INTO device_tokens (id, org_id, user_id, device_id, token) VALUES ($1,$2,$3,$4,$5)`,
			uuid.NewString(), orgA, who, "dev"+string(rune('a'+i)), "tok-"+uuid.NewString()); err != nil {
			t.Fatal(err)
		}
	}
	count := func(q string, args ...any) int {
		var n int
		if err := pool.QueryRow(ctx, q, args...).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	payload, _ := json.Marshal(map[string]string{"type": events.TypeUserAnonymised, "eventId": uuid.NewString(), "userId": user, "orgId": orgA})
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

	if n := count(`SELECT count(*) FROM device_tokens WHERE user_id = $1`, user); n != 0 {
		t.Fatalf("device tokens left for the deleted user: %d", n)
	}
	if n := count(`SELECT count(*) FROM device_tokens WHERE user_id = $1`, other); n != 1 {
		t.Fatalf("another user's device token was touched: %d", n)
	}
	if n := count(`SELECT count(*) FROM notifications WHERE recipient_id = $1 AND org_id = $2`, user, orgA); n != 0 {
		t.Fatalf("inbox left in the deleted workspace membership: %d", n)
	}
	if n := count(`SELECT count(*) FROM notifications WHERE recipient_id = $1 AND org_id = $2`, user, orgB); n != 1 {
		t.Fatalf("the other workspace's inbox must wait for ITS own event: %d", n)
	}
	if n := count(`SELECT count(*) FROM notifications WHERE recipient_id = $1`, other); n != 1 {
		t.Fatalf("another user's inbox was touched: %d", n)
	}
}

func TestUserAnonymised_MalformedIsDeadLetteredNotRetried(t *testing.T) {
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
	c := &Consumer{pool: pool, log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	payload, _ := json.Marshal(map[string]string{"type": events.TypeUserAnonymised, "eventId": uuid.NewString()})
	tx, err := pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx)
	if err := c.handle(ctx, tx, payload); err != errMalformed {
		t.Fatalf("got %v, want errMalformed", err)
	}
}

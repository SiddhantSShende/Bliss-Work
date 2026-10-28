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

// A rename pushes to every member except the renamer, exactly once even when Kafka redelivers, and
// leaves no notification row behind (the bell and the closed client kind enum never see it).
func TestChannelRenamedPushesToOtherMembersOnly_NoRow_NoDuplicates(t *testing.T) {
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
	rp := &recordingPusher{}
	c := &Consumer{pool: pool, log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	c.SetPusher(rp)

	actor, a, b := uuid.NewString(), uuid.NewString(), uuid.NewString()
	ev := events.ChannelRenamed{
		Type: events.TypeChannelRenamed, EventID: uuid.NewString(), OrgID: uuid.NewString(), ChannelID: uuid.NewString(),
		OldName: "ops", NewName: "ops-oncall", ActorID: actor, ActorDisplayName: "Asha", Members: []string{actor, a, b},
	}
	payload, _ := json.Marshal(ev)

	for range 2 { // the same event delivered twice
		tx, _ := pool.Begin(ctx)
		if err := c.channelRenamed(ctx, tx, payload); err != nil {
			t.Fatal(err)
		}
		_ = tx.Commit(ctx)
		if len(c.pending) > 0 {
			rp.Notify(c.pending)
		}
		c.pending = c.pending[:0]
	}

	if len(rp.got) != 2 {
		t.Fatalf("pushed %d times for one rename delivered twice, want 2 (one per non-actor member)", len(rp.got))
	}
	seen := map[string]bool{}
	for _, n := range rp.got {
		seen[n.RecipientID] = true
		if n.Kind != events.KindChannelRenamed || n.ChannelID != ev.ChannelID || n.ChannelName != "ops-oncall" ||
			n.Text != `Asha renamed "ops" to "ops-oncall"` {
			t.Fatalf("payload wrong: %+v", n)
		}
	}
	if seen[actor] || !seen[a] || !seen[b] {
		t.Fatalf("recipients = %v, want a and b but never the renamer", seen)
	}
	var rows int
	if err := pool.QueryRow(ctx, `SELECT count(*) FROM notifications WHERE channel_id = $1`, ev.ChannelID).Scan(&rows); err != nil {
		t.Fatal(err)
	}
	if rows != 0 {
		t.Fatalf("a rename stored %d notification rows, want none", rows)
	}

	// Unchanged / unattributed renames notify nobody.
	for _, bad := range []events.ChannelRenamed{
		{Type: ev.Type, EventID: uuid.NewString(), OrgID: ev.OrgID, ChannelID: ev.ChannelID, OldName: "x", NewName: "x", ActorID: actor, Members: ev.Members},
		{Type: ev.Type, EventID: uuid.NewString(), OrgID: ev.OrgID, ChannelID: ev.ChannelID, OldName: "x", NewName: "y", Members: ev.Members},
	} {
		raw, _ := json.Marshal(bad)
		tx, _ := pool.Begin(ctx)
		if err := c.channelRenamed(ctx, tx, raw); err != nil {
			t.Fatal(err)
		}
		_ = tx.Commit(ctx)
		if len(c.pending) != 0 {
			t.Fatalf("expected no push for %+v", bad)
		}
	}
}

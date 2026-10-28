package store

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/events"
)

// A rename is metadata: it writes no conversation message, publishes exactly one channel.renamed
// event addressed by the server-side roster, and does nothing at all when the name is unchanged.
func TestRenameChannel_PublishesEventAndWritesNoMessage(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	u := newUsers(t, s, orgID, "Jordan Doe", "Alex Lee", "Outsider")
	owner, alex, outsider := u[0], u[1], u[2]

	ch, err := s.CreateChannel(ctx, orgID, owner, "old name", false, []string{alex})
	if err != nil {
		t.Fatalf("CreateChannel: %v", err)
	}
	messageCount := func() (n int) {
		t.Helper()
		if err := s.withBypass(ctx, func(tx pgx.Tx) error {
			return tx.QueryRow(ctx, `SELECT count(*) FROM channel_messages WHERE channel_id = $1`, ch.ID).Scan(&n)
		}); err != nil {
			t.Fatal(err)
		}
		return n
	}
	renamedEvents := func() (out []events.ChannelRenamed) {
		t.Helper()
		if err := s.withBypass(ctx, func(tx pgx.Tx) error {
			rows, err := tx.Query(ctx,
				`SELECT payload FROM outbox WHERE kafka_key = $1 AND payload->>'type' = 'channel.renamed' ORDER BY id`, ch.ID)
			if err != nil {
				return err
			}
			defer rows.Close()
			for rows.Next() {
				var raw []byte
				if err := rows.Scan(&raw); err != nil {
					return err
				}
				var ev events.ChannelRenamed
				if err := json.Unmarshal(raw, &ev); err != nil {
					return err
				}
				out = append(out, ev)
			}
			return rows.Err()
		}); err != nil {
			t.Fatal(err)
		}
		return out
	}

	before := messageCount()
	got, err := s.RenameChannel(ctx, orgID, ch.ID, owner, nil, "new name")
	if err != nil {
		t.Fatalf("RenameChannel: %v", err)
	}
	if got.Name != "new name" {
		t.Fatalf("returned name = %q", got.Name)
	}
	var stored string
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT name FROM channels WHERE id = $1`, ch.ID).Scan(&stored)
	}); err != nil || stored != "new name" {
		t.Fatalf("persisted name = %q, %v", stored, err)
	}
	if n := messageCount(); n != before {
		t.Fatalf("rename changed the message count %d -> %d; it must write no message", before, n)
	}
	evs := renamedEvents()
	if len(evs) != 1 {
		t.Fatalf("got %d channel.renamed events, want 1", len(evs))
	}
	ev := evs[0]
	if ev.OldName != "old name" || ev.NewName != "new name" || ev.ActorID != owner || ev.ChannelID != ch.ID || ev.OrgID != orgID {
		t.Fatalf("event = %+v", ev)
	}
	if ev.ActorDisplayName != "Jordan Doe" {
		t.Errorf("actor display name = %q", ev.ActorDisplayName)
	}
	members := map[string]bool{}
	for _, m := range ev.Members {
		members[m] = true
	}
	if !members[owner] || !members[alex] || members[outsider] || len(members) != 2 {
		t.Fatalf("members = %v, want exactly the channel roster", ev.Members)
	}

	// Same name again: nothing changes, nothing is published.
	if _, err := s.RenameChannel(ctx, orgID, ch.ID, owner, nil, "new name"); err != nil {
		t.Fatal(err)
	}
	if n := len(renamedEvents()); n != 1 {
		t.Fatalf("a no-op rename published an event (now %d)", n)
	}

	// A non-manager cannot rename, and publishes nothing.
	if _, err := s.RenameChannel(ctx, orgID, ch.ID, alex, nil, "hijack"); err == nil {
		t.Fatal("a plain member renamed the channel")
	}
	if n := len(renamedEvents()); n != 1 {
		t.Fatalf("a refused rename published an event (now %d)", n)
	}
}

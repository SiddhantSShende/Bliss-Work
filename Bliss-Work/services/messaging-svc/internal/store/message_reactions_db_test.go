package store

// SetReaction / SetChannelReaction: one active reaction per user per message.
//
// DB test, not a Go unit test, for the same reason the other *_db_test.go
// files in this package are: the rule lives in the (message_id, user_id)
// primary key and its ON CONFLICT target (0044_message_reactions_one_per_user.sql),
// not in Go, so only a real Postgres proves switching emoji replaces the row
// instead of adding a second one, and that two racing switches on the same
// user+message leave exactly one reaction standing rather than two.
//
// See calls_lifecycle_db_test.go's header for the harness reused here
// (opt-in via MESSAGING_TEST_DATABASE_URL) and how to run it.

import (
	"context"
	"sync"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// seedDMMessage seeds a 1:1 conversation with two members and one message
// from the author, returning the message id.
func seedDMMessage(t *testing.T, s *Store, orgID, author, other string) string {
	t.Helper()
	ctx := context.Background()
	convID := uuid.Must(uuid.NewV7()).String()
	msgID := uuid.Must(uuid.NewV7()).String()
	low, high := orderedPair(author, other)
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx,
			`INSERT INTO conversations (id, org_id, user_low, user_high) VALUES ($1,$2,$3,$4)`,
			convID, orgID, low, high); err != nil {
			return err
		}
		for _, uid := range []string{author, other} {
			if _, err := tx.Exec(ctx,
				`INSERT INTO conversation_members (conversation_id, org_id, user_id) VALUES ($1,$2,$3)`,
				convID, orgID, uid); err != nil {
				return err
			}
		}
		_, err := tx.Exec(ctx,
			`INSERT INTO messages (id, org_id, conversation_id, seq, sender_id, body, client_msg_id)
			 VALUES ($1,$2,$3,1,$4,$5,$6)`,
			msgID, orgID, convID, author, "hello", uuid.Must(uuid.NewV7()).String())
		return err
	}); err != nil {
		t.Fatalf("seed DM message: %v", err)
	}
	return msgID
}

func TestSetReactionReplacesTheCallersPriorReaction(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	orgID := uuid.Must(uuid.NewV7()).String()
	alice := uuid.Must(uuid.NewV7()).String()
	bob := uuid.Must(uuid.NewV7()).String()
	msgID := seedDMMessage(t, s, orgID, alice, bob)

	// alice: 👍 then ❤️ — only ❤️ should remain, and bob's own reaction must
	// be untouched by alice switching.
	if _, err := s.SetReaction(ctx, orgID, alice, msgID, "👍", true); err != nil {
		t.Fatalf("react 👍: %v", err)
	}
	if _, err := s.SetReaction(ctx, orgID, bob, msgID, "👍", true); err != nil {
		t.Fatalf("bob react 👍: %v", err)
	}
	out, err := s.SetReaction(ctx, orgID, alice, msgID, "❤️", true)
	if err != nil {
		t.Fatalf("react ❤️: %v", err)
	}

	byEmoji := map[string]ReactionDTO{}
	for _, r := range out {
		byEmoji[r.Emoji] = r
	}
	if r, ok := byEmoji["👍"]; !ok || r.Count != 1 || r.Mine {
		t.Fatalf("after switch, 👍 = %+v, want count=1 mine=false (bob only)", r)
	}
	if r, ok := byEmoji["❤️"]; !ok || r.Count != 1 || !r.Mine {
		t.Fatalf("after switch, ❤️ = %+v, want count=1 mine=true (alice)", r)
	}

	// 👍 → ❤️ → 😂: only 😂 remains for alice.
	out, err = s.SetReaction(ctx, orgID, alice, msgID, "😂", true)
	if err != nil {
		t.Fatalf("react 😂: %v", err)
	}
	byEmoji = map[string]ReactionDTO{}
	for _, r := range out {
		byEmoji[r.Emoji] = r
	}
	if _, ok := byEmoji["❤️"]; ok {
		t.Fatalf("❤️ chip should have been dropped once its count hit 0, got %+v", out)
	}
	if r, ok := byEmoji["😂"]; !ok || r.Count != 1 || !r.Mine {
		t.Fatalf("after second switch, 😂 = %+v, want count=1 mine=true", r)
	}
	if r, ok := byEmoji["👍"]; !ok || r.Count != 1 || r.Mine {
		t.Fatalf("bob's 👍 should be unaffected by alice's switches, got %+v", r)
	}

	// Clicking the active reaction again removes it.
	out, err = s.SetReaction(ctx, orgID, alice, msgID, "😂", false)
	if err != nil {
		t.Fatalf("remove 😂: %v", err)
	}
	for _, r := range out {
		if r.Emoji == "😂" {
			t.Fatalf("😂 should be gone after toggling off, got %+v", out)
		}
	}
}

func TestSetReactionConcurrentSwitchLeavesExactlyOneReaction(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	orgID := uuid.Must(uuid.NewV7()).String()
	alice := uuid.Must(uuid.NewV7()).String()
	bob := uuid.Must(uuid.NewV7()).String()
	msgID := seedDMMessage(t, s, orgID, alice, bob)

	emoji := []string{"👍", "❤️", "😂", "🎉"}
	start := make(chan struct{})
	var wg sync.WaitGroup
	errs := make(chan error, len(emoji))
	for _, e := range emoji {
		wg.Add(1)
		go func(e string) {
			defer wg.Done()
			<-start
			_, err := s.SetReaction(ctx, orgID, alice, msgID, e, true)
			errs <- err
		}(e)
	}
	close(start)
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatalf("concurrent SetReaction: %v", err)
		}
	}

	var count int
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx,
			`SELECT count(*) FROM message_reactions WHERE message_id = $1 AND user_id = $2`,
			msgID, alice).Scan(&count)
	}); err != nil {
		t.Fatalf("count rows: %v", err)
	}
	if count != 1 {
		t.Fatalf("alice has %d reaction rows on the message after racing switches, want exactly 1", count)
	}
}

package store

// Star History (message_stars_history.go) against a real Postgres with RLS enforcing.
// See calls_lifecycle_db_test.go's header for the harness (opt-in via
// MESSAGING_TEST_DATABASE_URL) and how to run it.
//
// What these pin: the history is the CALLER's alone, it spans DMs and channels, it
// lists only what the caller could still open, and its pages neither skip nor repeat.

import (
	"context"
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

// nameUser gives a user a projection row (names appear in history entries).
func nameUser(t *testing.T, s *Store, orgID, userID, display string) {
	t.Helper()
	ctx := context.Background()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx,
			`INSERT INTO user_projection (user_id, org_id, username, display_name) VALUES ($1,$2,$3,$4)
			 ON CONFLICT (user_id) DO UPDATE SET display_name = EXCLUDED.display_name`,
			userID, orgID, "u-"+userID[:8], display)
		return err
	}); err != nil {
		t.Fatalf("name user: %v", err)
	}
}

func star(t *testing.T, s *Store, org, who, msg string, channel bool) {
	t.Helper()
	if err := s.SetMessageStar(context.Background(), org, who, msg, channel, true); err != nil {
		t.Fatalf("star: %v", err)
	}
}

func history(t *testing.T, s *Store, org, who string, limit int, cursor string) StarHistoryPage {
	t.Helper()
	p, err := s.StarredMessages(context.Background(), org, who, limit, cursor)
	if err != nil {
		t.Fatalf("StarredMessages: %v", err)
	}
	return p
}

func ids(p StarHistoryPage) []string {
	out := []string{}
	for _, it := range p.Items {
		out = append(out, it.MessageID)
	}
	return out
}

func TestStarHistory_SpansDMsAndChannels_NewestStarFirst_WithContext(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	alice, bob := seedMessageUsers(t, s, org)
	nameUser(t, s, org, alice, "Alice Ng")
	nameUser(t, s, org, bob, "Bob Rao")
	chID := seedChannelWithRoles(t, s, org, alice, map[string]string{bob: RoleMember})

	dm, err := s.SendMessage(ctx, org, bob, alice, "hello from bob", newID(), SendOptions{})
	if err != nil {
		t.Fatal(err)
	}
	ch1, err := s.SendChannelMessage(ctx, org, chID, bob, "channel hello", newID(), "", "", "")
	if err != nil {
		t.Fatal(err)
	}
	ch2, err := s.SendChannelMessage(ctx, org, chID, bob, "📎 report.pdf", newID(), "", "", "")
	if err != nil {
		t.Fatal(err)
	}

	// Starred oldest→newest: channel1, DM, channel2.
	star(t, s, org, alice, ch1.MessageID, true)
	time.Sleep(15 * time.Millisecond)
	star(t, s, org, alice, dm.MessageID, false)
	time.Sleep(15 * time.Millisecond)
	star(t, s, org, alice, ch2.MessageID, true)

	p := history(t, s, org, alice, 50, "")
	if got := ids(p); fmt.Sprint(got) != fmt.Sprint([]string{ch2.MessageID, dm.MessageID, ch1.MessageID}) {
		t.Fatalf("order = %v, want [channel2 dm channel1] (most recently starred first)", got)
	}
	if p.NextCursor != "" {
		t.Errorf("nextCursor = %q on a single page", p.NextCursor)
	}

	byID := map[string]StarredMessageDTO{}
	for _, it := range p.Items {
		byID[it.MessageID] = it
	}
	c := byID[ch1.MessageID]
	if c.Kind != StarKindChannel || c.ChannelID != chID || c.Body != "channel hello" || c.SenderID != bob ||
		c.SenderDisplayName != "Bob Rao" || c.ScopeName == "" || c.StarredAt == "" || c.CreatedAt == "" || c.Seq == 0 {
		t.Errorf("channel entry = %+v", c)
	}
	d := byID[dm.MessageID]
	if d.Kind != StarKindDM || d.ConversationID != dm.ConversationID || d.PeerID != bob || d.ScopeName != "Bob Rao" ||
		d.Body != "hello from bob" || d.SenderID != bob || d.SenderDisplayName != "Bob Rao" {
		t.Errorf("DM entry = %+v (the peer is Bob, who also sent it)", d)
	}
	if byID[ch2.MessageID].Body != "📎 report.pdf" {
		t.Errorf("attachment-bearing body not preserved: %q", byID[ch2.MessageID].Body)
	}
}

func TestStarHistory_IsPersonal_AndUnstarOnlyAffectsTheCaller(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	alice, bob := seedMessageUsers(t, s, org)
	chID := seedChannelWithRoles(t, s, org, alice, map[string]string{bob: RoleMember})
	m, _ := s.SendChannelMessage(ctx, org, chID, alice, "shared message", newID(), "", "", "")

	star(t, s, org, alice, m.MessageID, true)
	star(t, s, org, bob, m.MessageID, true)

	// Each sees exactly their own star, never the other's.
	if got := ids(history(t, s, org, alice, 50, "")); len(got) != 1 {
		t.Fatalf("alice = %v", got)
	}
	// Bob unstars: Alice's star is untouched.
	if err := s.SetMessageStar(ctx, org, bob, m.MessageID, true, false); err != nil {
		t.Fatal(err)
	}
	if got := ids(history(t, s, org, bob, 50, "")); len(got) != 0 {
		t.Errorf("bob after unstar = %v, want none", got)
	}
	if got := ids(history(t, s, org, alice, 50, "")); len(got) != 1 || got[0] != m.MessageID {
		t.Errorf("alice after bob's unstar = %v, want her star intact", got)
	}
	// A user who starred nothing has an empty (not nil, not erroring) history.
	p := history(t, s, org, newID(), 50, "")
	if p.Items == nil || len(p.Items) != 0 {
		t.Errorf("empty history = %+v", p)
	}
}

func TestStarHistory_NoDuplicatesFromRepeatedStars(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	alice, bob := seedMessageUsers(t, s, org)
	m, _ := s.SendMessage(ctx, org, bob, alice, "hi", newID(), SendOptions{})
	for i := 0; i < 5; i++ {
		star(t, s, org, alice, m.MessageID, false) // a retried request, five times
	}
	var rows int
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM message_stars WHERE message_id=$1 AND user_id=$2`, m.MessageID, alice).Scan(&rows)
	})
	if rows != 1 {
		t.Fatalf("star rows = %d, want exactly 1", rows)
	}
	if got := ids(history(t, s, org, alice, 50, "")); len(got) != 1 {
		t.Fatalf("history = %v", got)
	}
}

func TestStarHistory_OmitsWhatTheCallerCouldNoLongerOpen(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	alice, bob := seedMessageUsers(t, s, org)
	chID := seedChannelWithRoles(t, s, org, bob, map[string]string{alice: RoleMember})
	chKept, _ := s.SendChannelMessage(ctx, org, chID, bob, "keep", newID(), "", "", "")
	chDeleted, _ := s.SendChannelMessage(ctx, org, chID, bob, "will be deleted", newID(), "", "", "")
	chHidden, _ := s.SendChannelMessage(ctx, org, chID, bob, "will be hidden", newID(), "", "", "")
	dmKept, _ := s.SendMessage(ctx, org, bob, alice, "dm keep", newID(), SendOptions{})
	dmDeleted, _ := s.SendMessage(ctx, org, bob, alice, "dm deleted", newID(), SendOptions{})
	dmHidden, _ := s.SendMessage(ctx, org, bob, alice, "dm hidden", newID(), SendOptions{})
	for _, id := range []string{chKept.MessageID, chDeleted.MessageID, chHidden.MessageID} {
		star(t, s, org, alice, id, true)
	}
	for _, id := range []string{dmKept.MessageID, dmDeleted.MessageID, dmHidden.MessageID} {
		star(t, s, org, alice, id, false)
	}

	// Bob deletes one of each for everyone; Alice "deletes for me" one of each.
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `UPDATE channel_messages SET deleted_for_all_at = now() WHERE id = $1`, chDeleted.MessageID); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `UPDATE messages SET deleted_for_all_at = now() WHERE id = $1`, dmDeleted.MessageID)
		return err
	}); err != nil {
		t.Fatal(err)
	}
	if err := s.HideChannelMessage(ctx, org, alice, chHidden.MessageID); err != nil {
		t.Fatal(err)
	}
	if err := s.HideMessage(ctx, org, alice, dmHidden.MessageID); err != nil {
		t.Fatal(err)
	}

	got := map[string]bool{}
	for _, id := range ids(history(t, s, org, alice, 50, "")) {
		got[id] = true
	}
	if len(got) != 2 || !got[chKept.MessageID] || !got[dmKept.MessageID] {
		t.Fatalf("history = %v, want only the two kept messages", got)
	}

	// Leaving the channel hides its stars from the history; re-joining brings them back.
	if err := s.LeaveChannel(ctx, org, chID, alice); err != nil {
		t.Fatalf("leave: %v", err)
	}
	for _, id := range ids(history(t, s, org, alice, 50, "")) {
		if id == chKept.MessageID {
			t.Fatal("a channel message from a channel the caller left is still in the history")
		}
	}
	// The star row itself was kept (so the caller can unstar, and it returns on re-join).
	var rows int
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM message_stars WHERE message_id=$1 AND user_id=$2`, chKept.MessageID, alice).Scan(&rows)
	})
	if rows != 1 {
		t.Errorf("star row for the left channel = %d, want it kept", rows)
	}
}

func TestStarHistory_PagesNeverSkipOrRepeat_EvenWithTiesAndChangesMidway(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	alice, bob := seedMessageUsers(t, s, org)
	chID := seedChannelWithRoles(t, s, org, bob, map[string]string{alice: RoleMember})

	var all []string
	for i := 0; i < 23; i++ {
		var id string
		if i%2 == 0 {
			m, err := s.SendChannelMessage(ctx, org, chID, bob, fmt.Sprintf("c%02d", i), newID(), "", "", "")
			if err != nil {
				t.Fatal(err)
			}
			id = m.MessageID
			star(t, s, org, alice, id, true)
		} else {
			m, err := s.SendMessage(ctx, org, bob, alice, fmt.Sprintf("d%02d", i), newID(), SendOptions{})
			if err != nil {
				t.Fatal(err)
			}
			id = m.MessageID
			star(t, s, org, alice, id, false)
		}
		all = append(all, id)
	}
	// Force a run of IDENTICAL timestamps: only the id can then break the ties.
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE message_stars SET created_at = date_trunc('second', now()) WHERE user_id = $1`, alice)
		return err
	}); err != nil {
		t.Fatal(err)
	}

	seen := map[string]bool{}
	cursor, pages := "", 0
	for {
		p := history(t, s, org, alice, 5, cursor)
		if len(p.Items) > 5 {
			t.Fatalf("page of %d exceeds limit", len(p.Items))
		}
		for _, it := range p.Items {
			if seen[it.MessageID] {
				t.Fatalf("%s appears on two pages", it.MessageID)
			}
			seen[it.MessageID] = true
		}
		pages++
		// A new star and an unstar between pages must not disturb what is still ahead.
		if pages == 2 {
			star(t, s, org, alice, all[0], true)
		}
		if p.NextCursor == "" {
			break
		}
		cursor = p.NextCursor
		if pages > 10 {
			t.Fatal("never terminated")
		}
	}
	if len(seen) != 23 {
		t.Fatalf("paged through %d distinct messages, want 23", len(seen))
	}
	if pages != 5 { // 5+5+5+5+3
		t.Errorf("pages = %d, want 5", pages)
	}
}

func TestStarHistory_BadCursorAndLimits(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	alice, _ := seedMessageUsers(t, s, org)
	for _, bad := range []string{"not-base64!!", "YWJj", ""} {
		if bad == "" {
			continue
		}
		if _, err := s.StarredMessages(ctx, org, alice, 10, bad); !errors.Is(err, ErrBadStarCursor) {
			t.Errorf("cursor %q: err = %v, want ErrBadStarCursor", bad, err)
		}
	}
	forged := encodeStarCursor(time.Now(), "not-a-uuid")
	if _, err := s.StarredMessages(ctx, org, alice, 10, forged); !errors.Is(err, ErrBadStarCursor) {
		t.Errorf("forged cursor: err = %v", err)
	}
	// An absurd limit is clamped, not an error.
	if _, err := s.StarredMessages(ctx, org, alice, 1_000_000, ""); err != nil {
		t.Errorf("huge limit: %v", err)
	}
	if _, err := s.StarredMessages(ctx, org, alice, -5, ""); err != nil {
		t.Errorf("negative limit: %v", err)
	}
}

func TestStarHistory_CrossOrgIsolation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgA, orgB := newID(), newID()
	alice, bob := seedMessageUsers(t, s, orgA)
	m, _ := s.SendMessage(ctx, orgA, bob, alice, "private to org A", newID(), SendOptions{})
	star(t, s, orgA, alice, m.MessageID, false)

	// The same user id presented under another org sees nothing.
	if got := ids(history(t, s, orgB, alice, 50, "")); len(got) != 0 {
		t.Fatalf("another org's history = %v", got)
	}
	// And cannot star it from there either.
	if err := s.SetMessageStar(ctx, orgB, alice, m.MessageID, false, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("cross-org star: err = %v, want ErrForbidden", err)
	}
}

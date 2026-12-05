package store

// Seen counts and the Seen / Not Seen Yet lists for channel messages, against a
// real Postgres under the service's own least-privilege role (RLS in force).
//
// A DB test because the behaviour IS the SQL: which cursors have reached which
// seq, who is excluded, how the two lists page. See calls_lifecycle_db_test.go's
// header for the harness (opt-in via MESSAGING_TEST_DATABASE_URL) and how to run
// it.

import (
	"context"
	"errors"
	"fmt"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

type seenFixture struct {
	org, channel string
	sender       string
	// readers have projections named "Reader <n>"; msgs are the sender's messages, seq 1..n.
	members []string
	msgs    []string
}

func id() string { return uuid.Must(uuid.NewV7()).String() }

// seedSeen builds one channel: `sender` plus `memberCount` other members, all with
// projections, and `msgCount` messages from the sender at seq 1..msgCount.
func seedSeen(t *testing.T, s *Store, memberCount, msgCount int) seenFixture {
	t.Helper()
	ctx := context.Background()
	f := seenFixture{org: id(), channel: id(), sender: id()}
	for i := 0; i < memberCount; i++ {
		f.members = append(f.members, id())
	}
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `INSERT INTO channels (id, org_id, name, created_by) VALUES ($1,$2,$3,$4)`,
			f.channel, f.org, "seen-"+f.channel[:8], f.sender); err != nil {
			return err
		}
		all := append([]string{f.sender}, f.members...)
		for i, uid := range all {
			name := "Sender"
			if i > 0 {
				name = fmt.Sprintf("Reader %02d", i)
			}
			if _, err := tx.Exec(ctx, `INSERT INTO channel_members (channel_id, org_id, user_id) VALUES ($1,$2,$3)`,
				f.channel, f.org, uid); err != nil {
				return err
			}
			if _, err := tx.Exec(ctx,
				`INSERT INTO user_projection (user_id, org_id, username, display_name) VALUES ($1,$2,$3,$4)
				 ON CONFLICT (user_id) DO NOTHING`, uid, f.org, fmt.Sprintf("user%d", i), name); err != nil {
				return err
			}
		}
		for seq := 1; seq <= msgCount; seq++ {
			mid := id()
			f.msgs = append(f.msgs, mid)
			if _, err := tx.Exec(ctx,
				`INSERT INTO channel_messages (id, org_id, channel_id, seq, sender_id, body, client_msg_id)
				 VALUES ($1,$2,$3,$4,$5,$6,$7)`, mid, f.org, f.channel, seq, f.sender, "hello", id()); err != nil {
				return err
			}
		}
		// The messages above were inserted directly, so the channel's own sequence counter must be brought in line with them,
		// exactly as AppendChannelMessage would have. MarkChannelRead clamps a cursor to this counter (read_ceiling.go: a cursor
		// past the newest seq would mark FUTURE messages read), so a fixture that leaves it at 0 makes every cursor clamp to 0.
		_, err := tx.Exec(ctx, `UPDATE channels SET seq_counter = $2 WHERE id = $1`, f.channel, msgCount)
		return err
	}); err != nil {
		t.Fatalf("seed: %v", err)
	}
	return f
}

func (f seenFixture) read(t *testing.T, s *Store, reader string, upTo int64) {
	t.Helper()
	if err := s.MarkChannelRead(context.Background(), f.org, reader, f.channel, upTo); err != nil {
		t.Fatalf("MarkChannelRead: %v", err)
	}
}

func counts(t *testing.T, s *Store, f seenFixture, caller string, ids ...string) map[string]ChannelSeenCountDTO {
	t.Helper()
	got, err := s.ChannelSeenCounts(context.Background(), f.org, caller, f.channel, ids)
	if err != nil {
		t.Fatalf("ChannelSeenCounts: %v", err)
	}
	m := map[string]ChannelSeenCountDTO{}
	for _, c := range got {
		m[c.MessageID] = c
	}
	return m
}

func TestChannelSeenCountsFollowTheReadCursors(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 4, 3) // sender + 4 readers, messages at seq 1..3

	// Nobody has read anything: 0 of 4, for every message — never "Seen by 1" from the sender.
	c := counts(t, s, f, f.sender, f.msgs...)
	for _, m := range f.msgs {
		if c[m].SeenCount != 0 || c[m].EligibleCount != 4 {
			t.Fatalf("before any read: %+v, want 0 of 4", c[m])
		}
	}

	f.read(t, s, f.members[0], 1) // reader 1 has reached message 1 only
	f.read(t, s, f.members[1], 2)
	f.read(t, s, f.members[2], 3)

	c = counts(t, s, f, f.sender, f.msgs...)
	want := []int{3, 2, 1} // message 1 reached by three cursors, 2 by two, 3 by one
	for i, m := range f.msgs {
		if c[m].SeenCount != want[i] || c[m].EligibleCount != 4 {
			t.Errorf("message %d: %+v, want %d of 4", i+1, c[m], want[i])
		}
	}
}

func TestChannelReadCursorNeverMovesBackwardsAndDoesNotDuplicate(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 1, 3)
	r := f.members[0]

	f.read(t, s, r, 3)
	f.read(t, s, r, 3) // a retry after a reconnect
	f.read(t, s, r, 1) // an older tab reporting an older position
	c := counts(t, s, f, f.sender, f.msgs...)
	for i, m := range f.msgs {
		if c[m].SeenCount != 1 {
			t.Errorf("message %d seen=%d after retries and a stale write, want exactly 1 (one cursor, no duplicates, not pulled back)", i+1, c[m].SeenCount)
		}
	}
	var rows int
	_ = s.withBypass(context.Background(), func(tx pgx.Tx) error {
		return tx.QueryRow(context.Background(),
			`SELECT count(*) FROM channel_members WHERE channel_id = $1 AND user_id = $2`, f.channel, r).Scan(&rows)
	})
	if rows != 1 {
		t.Fatalf("membership rows = %d, want 1", rows)
	}
}

func TestChannelSeenByListsTheRealReadersAndTheOthersSeparately(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 5, 2)
	ctx := context.Background()
	f.read(t, s, f.members[1], 2) // Reader 02 read both
	f.read(t, s, f.members[3], 1) // Reader 04 read the first only
	m1, m2 := f.msgs[0], f.msgs[1]

	seen, err := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, m1, SeenByStatusSeen, 50, 0)
	if err != nil {
		t.Fatalf("seen m1: %v", err)
	}
	names := func(l []ChannelSeenMemberDTO) []string {
		out := []string{}
		for _, m := range l {
			out = append(out, m.Name)
		}
		return out
	}
	if seen.SeenCount != 2 || seen.EligibleCount != 5 || len(seen.Members) != 2 {
		t.Fatalf("m1 seen = %+v, want 2 of 5 with 2 members", seen)
	}
	for _, m := range seen.Members {
		if m.ReadAt == "" {
			t.Errorf("seen member %q has no read time", m.Name)
		}
		if m.UserID == f.sender {
			t.Fatal("the sender is listed as having seen their own message")
		}
	}

	unseen, err := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, m1, SeenByStatusUnseen, 50, 0)
	if err != nil {
		t.Fatalf("unseen m1: %v", err)
	}
	if got := names(unseen.Members); fmt.Sprint(got) != "[Reader 01 Reader 03 Reader 05]" {
		t.Errorf("m1 not seen yet = %v, want [Reader 01 Reader 03 Reader 05] alphabetically", got)
	}
	for _, m := range unseen.Members {
		if m.ReadAt != "" {
			t.Errorf("a member who has NOT seen it has a read time: %+v", m)
		}
	}

	// Message 2 was reached only by Reader 02.
	seen2, _ := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, m2, SeenByStatusSeen, 50, 0)
	if got := names(seen2.Members); fmt.Sprint(got) != "[Reader 02]" || seen2.SeenCount != 1 {
		t.Errorf("m2 seen = %v (%d), want [Reader 02] (1)", got, seen2.SeenCount)
	}
	// The two lists partition the eligible members.
	un2, _ := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, m2, SeenByStatusUnseen, 50, 0)
	if len(seen2.Members)+len(un2.Members) != seen2.EligibleCount {
		t.Errorf("seen %d + unseen %d != eligible %d", len(seen2.Members), len(un2.Members), seen2.EligibleCount)
	}
}

func TestChannelSeenByPagesWithoutSkippingOrRepeating(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 25, 1)
	ctx := context.Background()
	for i := 0; i < 8; i++ {
		f.read(t, s, f.members[i], 1)
	}
	for _, tc := range []struct {
		status string
		total  int
	}{{SeenByStatusSeen, 8}, {SeenByStatusUnseen, 17}} {
		got := map[string]bool{}
		pages := 0
		for offset := 0; ; offset += 5 {
			p, err := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, f.msgs[0], tc.status, 5, offset)
			if err != nil {
				t.Fatalf("%s page: %v", tc.status, err)
			}
			if p.SeenCount != 8 || p.EligibleCount != 25 {
				t.Fatalf("%s totals = %d of %d, want 8 of 25 on every page", tc.status, p.SeenCount, p.EligibleCount)
			}
			if len(p.Members) > 5 {
				t.Fatalf("page of %d exceeds the limit", len(p.Members))
			}
			for _, m := range p.Members {
				if got[m.UserID] {
					t.Fatalf("%s: %s appears on two pages", tc.status, m.Name)
				}
				got[m.UserID] = true
			}
			pages++
			if !p.HasMore {
				break
			}
			if pages > 10 {
				t.Fatal("never stopped paging")
			}
		}
		if len(got) != tc.total {
			t.Errorf("%s: paged through %d members, want %d", tc.status, len(got), tc.total)
		}
	}
}

func TestChannelSeenExcludesDeactivatedMembers(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 3, 1)
	ctx := context.Background()
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE user_projection SET active = false WHERE user_id = $1`, f.members[2])
		return err
	})
	c := counts(t, s, f, f.sender, f.msgs[0])[f.msgs[0]]
	if c.EligibleCount != 2 {
		t.Fatalf("eligible = %d, want 2 (a deactivated account can never read it)", c.EligibleCount)
	}
	un, _ := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, f.msgs[0], SeenByStatusUnseen, 50, 0)
	for _, m := range un.Members {
		if m.UserID == f.members[2] {
			t.Fatal("a deactivated member is listed under Not Seen Yet")
		}
	}
}

func TestChannelSeenWithNobodyElseInTheChannelIsZeroOfZero(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 0, 1)
	c, ok := counts(t, s, f, f.sender, f.msgs[0])[f.msgs[0]]
	if !ok || c.SeenCount != 0 || c.EligibleCount != 0 {
		t.Fatalf("got %+v present=%v, want 0 of 0 present", c, ok)
	}
}

func TestChannelSeenIsSenderOnlyAndMembersOnly(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 2, 1)
	other := seedSeen(t, s, 1, 1) // a different channel (and org) with its own message
	ctx := context.Background()
	f.read(t, s, f.members[0], 1)
	msg := f.msgs[0]

	// A member who is not the sender: refused, and told nothing.
	if _, err := s.ChannelMessageSeenBy(ctx, f.org, f.members[0], f.channel, msg, SeenByStatusSeen, 50, 0); !errors.Is(err, ErrForbidden) {
		t.Errorf("another member asking for the seen-by list: err = %v, want ErrForbidden", err)
	}
	if got := counts(t, s, f, f.members[0], msg); len(got) != 0 {
		t.Errorf("another member's counts request returned %+v, want nothing about a message that is not theirs", got)
	}

	// Someone who is not in the channel at all.
	outsider := id()
	if _, err := s.ChannelMessageSeenBy(ctx, f.org, outsider, f.channel, msg, SeenByStatusSeen, 50, 0); !errors.Is(err, ErrForbidden) {
		t.Errorf("outsider seen-by: err = %v, want ErrForbidden", err)
	}
	if _, err := s.ChannelSeenCounts(ctx, f.org, outsider, f.channel, []string{msg}); !errors.Is(err, ErrForbidden) {
		t.Errorf("outsider counts: err = %v, want ErrForbidden", err)
	}
	// A member of ANOTHER org reaching for this channel.
	if _, err := s.ChannelMessageSeenBy(ctx, other.org, other.sender, f.channel, msg, SeenByStatusSeen, 50, 0); err == nil {
		t.Error("a user from another org read this channel's receipts")
	}

	// A message id from a different channel, asked about through this channel.
	if _, err := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, other.msgs[0], SeenByStatusSeen, 50, 0); !errors.Is(err, ErrNotFound) {
		t.Errorf("a message of another channel: err = %v, want ErrNotFound", err)
	}
	if got := counts(t, s, f, f.sender, other.msgs[0]); len(got) != 0 {
		t.Errorf("counts leaked another channel's message: %+v", got)
	}

	// An unknown list name is refused rather than answered with the wrong list.
	if _, err := s.ChannelMessageSeenBy(ctx, f.org, f.sender, f.channel, msg, "everyone", 50, 0); !errors.Is(err, ErrNotFound) {
		t.Errorf("unknown status: err = %v, want ErrNotFound", err)
	}
}

func TestChannelSeenIgnoresMessagesOfOtherSenders(t *testing.T) {
	s := lifecycleStore(t)
	f := seedSeen(t, s, 2, 1)
	ctx := context.Background()
	// A message by Reader 01; the original sender asks about it.
	theirs := id()
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO channel_messages (id, org_id, channel_id, seq, sender_id, body, client_msg_id)
			VALUES ($1,$2,$3,2,$4,'x',$5)`, theirs, f.org, f.channel, f.members[0], id())
		return err
	})
	if got := counts(t, s, f, f.sender, f.msgs[0], theirs); len(got) != 1 {
		t.Fatalf("counts = %+v, want only the caller's own message", got)
	}
	// The AUTHOR of that message may ask, and the original sender is then an eligible reader of it.
	c := counts(t, s, f, f.members[0], theirs)[theirs]
	if c.EligibleCount != 2 {
		t.Errorf("eligible for Reader 01's message = %d, want 2 (the channel's other members)", c.EligibleCount)
	}
}

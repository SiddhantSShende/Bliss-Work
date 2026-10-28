package store

// Starring messages (0034_message_stars.sql), against a real Postgres with RLS
// enforcing. See calls_lifecycle_db_test.go's header for the harness
// (opt-in via MESSAGING_TEST_DATABASE_URL) and how to run it.
//
// What these pin is the AUTHORIZATION model, which is the part a mock cannot
// check: a star is personal (nobody else sees it), and only a member of the
// message's own conversation/channel may set or read one.

import (
	"context"
	"errors"
	"testing"
)

func TestChannelStars_SetListUnstar_AreIdempotentAndPersonal(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := newID()
	owner, member := newID(), newID()
	channelID := seedChannelWithRoles(t, s, orgID, owner, map[string]string{member: RoleMember})

	m1, err := s.SendChannelMessage(ctx, orgID, channelID, owner, "first message", newID(), "", "", "")
	if err != nil {
		t.Fatalf("send 1: %v", err)
	}
	m2, err := s.SendChannelMessage(ctx, orgID, channelID, owner, "second message", newID(), "", "", "")
	if err != nil {
		t.Fatalf("send 2: %v", err)
	}

	// member stars both (m1 first, then m2), and stars m1 AGAIN — must not duplicate or reorder.
	for _, id := range []string{m1.MessageID, m2.MessageID, m1.MessageID} {
		if err := s.SetMessageStar(ctx, orgID, member, id, true, true); err != nil {
			t.Fatalf("star %s: %v", id, err)
		}
	}
	ids, err := s.StarredMessageIDs(ctx, orgID, member, channelID, true)
	if err != nil {
		t.Fatalf("ids: %v", err)
	}
	if len(ids) != 2 || ids[0] != m2.MessageID || ids[1] != m1.MessageID {
		t.Fatalf("ids = %v, want [m2 m1] (newest star first, no duplicate)", ids)
	}

	// The decrypted listing is the same two messages with their real bodies.
	msgs, err := s.ChannelStarredMessages(ctx, orgID, channelID, member)
	if err != nil {
		t.Fatalf("starred messages: %v", err)
	}
	if len(msgs) != 2 || msgs[0].ID != m2.MessageID || msgs[0].Body != "second message" ||
		msgs[1].ID != m1.MessageID || msgs[1].Body != "first message" {
		t.Fatalf("starred messages = %+v", msgs)
	}

	// PERSONAL: the owner starred nothing, and sees nothing of the member's stars.
	if got, err := s.StarredMessageIDs(ctx, orgID, owner, channelID, true); err != nil || len(got) != 0 {
		t.Fatalf("owner's stars = %v, %v; want none", got, err)
	}
	if got, err := s.ChannelStarredMessages(ctx, orgID, channelID, owner); err != nil || len(got) != 0 {
		t.Fatalf("owner's starred messages = %v, %v; want none", got, err)
	}

	// Unstar (twice — idempotent) leaves only m2.
	for i := 0; i < 2; i++ {
		if err := s.SetMessageStar(ctx, orgID, member, m1.MessageID, true, false); err != nil {
			t.Fatalf("unstar: %v", err)
		}
	}
	ids, _ = s.StarredMessageIDs(ctx, orgID, member, channelID, true)
	if len(ids) != 1 || ids[0] != m2.MessageID {
		t.Fatalf("after unstar ids = %v, want [m2]", ids)
	}
}

func TestChannelStars_NonMemberAndCrossOrgAreForbidden(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := newID()
	owner := newID()
	channelID := seedChannelWithRoles(t, s, orgID, owner, nil)
	msg, err := s.SendChannelMessage(ctx, orgID, channelID, owner, "secret", newID(), "", "", "")
	if err != nil {
		t.Fatalf("send: %v", err)
	}

	outsider := newID() // same org, not a member
	if err := s.SetMessageStar(ctx, orgID, outsider, msg.MessageID, true, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("non-member star: err = %v, want ErrForbidden", err)
	}
	if _, err := s.StarredMessageIDs(ctx, orgID, outsider, channelID, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("non-member ids: err = %v, want ErrForbidden", err)
	}
	if _, err := s.ChannelStarredMessages(ctx, orgID, channelID, outsider); !errors.Is(err, ErrForbidden) {
		t.Errorf("non-member starred messages: err = %v, want ErrForbidden", err)
	}

	// A member of ANOTHER org (even holding a valid message id) is refused too.
	otherOrg := newID()
	if err := s.SetMessageStar(ctx, otherOrg, owner, msg.MessageID, true, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("cross-org star: err = %v, want ErrForbidden", err)
	}

	// The channel route must not resolve a DM message id, and vice versa.
	alice, bob := seedMessageUsers(t, s, orgID)
	dm, err := s.SendMessage(ctx, orgID, alice, bob, "dm", newID(), SendOptions{})
	if err != nil {
		t.Fatalf("dm send: %v", err)
	}
	if err := s.SetMessageStar(ctx, orgID, alice, dm.MessageID, true, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("DM id on the channel route: err = %v, want ErrForbidden", err)
	}
	if err := s.SetMessageStar(ctx, orgID, owner, msg.MessageID, false, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("channel id on the DM route: err = %v, want ErrForbidden", err)
	}
}

func TestChannelStars_DeletedAndHiddenMessages(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := newID()
	owner, member := newID(), newID()
	channelID := seedChannelWithRoles(t, s, orgID, owner, map[string]string{member: RoleMember})

	keep, _ := s.SendChannelMessage(ctx, orgID, channelID, owner, "keep", newID(), "", "", "")
	gone, _ := s.SendChannelMessage(ctx, orgID, channelID, owner, "gone", newID(), "", "", "")
	hidden, _ := s.SendChannelMessage(ctx, orgID, channelID, owner, "hidden", newID(), "", "", "")
	for _, id := range []string{keep.MessageID, gone.MessageID, hidden.MessageID} {
		if err := s.SetMessageStar(ctx, orgID, member, id, true, true); err != nil {
			t.Fatalf("star: %v", err)
		}
	}

	if err := s.DeleteChannelMessageForAll(ctx, orgID, owner, gone.MessageID, nil); err != nil {
		t.Fatalf("delete for all: %v", err)
	}
	if err := s.HideChannelMessage(ctx, orgID, member, hidden.MessageID); err != nil {
		t.Fatalf("hide: %v", err)
	}

	msgs, err := s.ChannelStarredMessages(ctx, orgID, channelID, member)
	if err != nil {
		t.Fatalf("starred: %v", err)
	}
	if len(msgs) != 1 || msgs[0].ID != keep.MessageID {
		t.Fatalf("starred = %+v; want only the untouched message (no tombstone, no hidden)", msgs)
	}

	// A tombstone cannot be NEWLY starred, but the star left on it can be removed.
	other, _ := s.SendChannelMessage(ctx, orgID, channelID, owner, "other", newID(), "", "", "")
	if err := s.DeleteChannelMessageForAll(ctx, orgID, owner, other.MessageID, nil); err != nil {
		t.Fatalf("delete other: %v", err)
	}
	if err := s.SetMessageStar(ctx, orgID, member, other.MessageID, true, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("star a tombstone: err = %v, want ErrForbidden", err)
	}
	if err := s.SetMessageStar(ctx, orgID, member, gone.MessageID, true, false); err != nil {
		t.Errorf("unstar a tombstone: err = %v, want nil", err)
	}
}

func TestDMStars_ArePersonalAndMembersOnly(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := newID()
	alice, bob := seedMessageUsers(t, s, orgID)

	m, err := s.SendMessage(ctx, orgID, alice, bob, "hello bob", newID(), SendOptions{})
	if err != nil {
		t.Fatalf("send: %v", err)
	}
	if err := s.SetMessageStar(ctx, orgID, alice, m.MessageID, false, true); err != nil {
		t.Fatalf("alice star: %v", err)
	}
	if err := s.SetMessageStar(ctx, orgID, alice, m.MessageID, false, true); err != nil {
		t.Fatalf("alice star again: %v", err)
	}

	ids, err := s.StarredMessageIDs(ctx, orgID, alice, m.ConversationID, false)
	if err != nil || len(ids) != 1 || ids[0] != m.MessageID {
		t.Fatalf("alice ids = %v, %v", ids, err)
	}
	// Bob is in the conversation but starred nothing: he must not see alice's star.
	if ids, err := s.StarredMessageIDs(ctx, orgID, bob, m.ConversationID, false); err != nil || len(ids) != 0 {
		t.Fatalf("bob ids = %v, %v; want none", ids, err)
	}
	// A stranger can neither star in nor read this conversation.
	eve := newID()
	if err := s.SetMessageStar(ctx, orgID, eve, m.MessageID, false, true); !errors.Is(err, ErrForbidden) {
		t.Errorf("stranger star: err = %v, want ErrForbidden", err)
	}
	if _, err := s.StarredMessageIDs(ctx, orgID, eve, m.ConversationID, false); !errors.Is(err, ErrForbidden) {
		t.Errorf("stranger ids: err = %v, want ErrForbidden", err)
	}

	if err := s.SetMessageStar(ctx, orgID, alice, m.MessageID, false, false); err != nil {
		t.Fatalf("unstar: %v", err)
	}
	if ids, _ := s.StarredMessageIDs(ctx, orgID, alice, m.ConversationID, false); len(ids) != 0 {
		t.Fatalf("after unstar ids = %v", ids)
	}
}

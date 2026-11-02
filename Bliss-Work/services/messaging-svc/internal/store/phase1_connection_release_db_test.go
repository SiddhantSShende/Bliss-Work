package store

// Phase 1 (PostgreSQL connection-pool starvation remediation): regression
// coverage for the REST backfill endpoints this phase moved onto the
// warm-then-decrypt-after-commit split — ChannelMessages, ListMessages,
// ListThreadMessages, ChannelStarredMessages, StarredMessages and
// ListUnresolvedDeadLetters. Each now warms every DEK version its page needs
// WHILE its tx (and pooled connection) is open, commits, and only then
// decrypts with DecryptCached — see PeekVersion/WarmVersions/DecryptCached in
// internal/crypto/crypto.go, and warmMessageBodyVersions/decryptMessageCached
// in threads.go.
//
// Splitting decrypt out from the transaction is only safe if every row still
// decrypts correctly, including rows whose ciphertext was written under a DEK
// version that has since been rotated away — exactly the hazard
// batch_decrypt_db_test.go already covers for ListChannels/ListConversations/
// ListOpenChannels. These tests are that same regression shape, extended to
// the five call sites this phase touched.
//
// Must be a DB test, not a Go unit test: RotateOrgDEK writes org_keys, and
// every warm-up here reads it back under RLS. See calls_lifecycle_db_test.go's
// header for how to run this (opt-in via MESSAGING_TEST_DATABASE_URL).

import (
	"context"
	"crypto/sha256"
	"fmt"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// TestChannelMessagesDecryptAcrossADEKRotation covers the per-row-loop site
// this phase fixed in channels_read.go (ChannelMessages used to call
// s.crypto.Decrypt in a loop before tx.Commit).
func TestChannelMessagesDecryptAcrossADEKRotation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	orgID := uuid.Must(uuid.NewV7()).String()
	callerID := uuid.Must(uuid.NewV7()).String()

	channel, err := s.CreateChannel(ctx, orgID, callerID, "phase1-chan-"+uuid.Must(uuid.NewV7()).String()[:8], false, nil)
	if err != nil {
		t.Fatalf("CreateChannel: %v", err)
	}
	channelID := channel.ID
	if _, err := s.SendChannelMessage(ctx, orgID, channelID, callerID, "before rotation", uuid.Must(uuid.NewV7()).String(), "", "", ""); err != nil {
		t.Fatalf("SendChannelMessage (pre-rotation): %v", err)
	}

	oldV, newV, err := s.RotateOrgDEK(ctx, orgID)
	if err != nil {
		t.Fatalf("RotateOrgDEK: %v", err)
	}
	if newV != oldV+1 {
		t.Fatalf("RotateOrgDEK: old=%d new=%d, want new = old + 1", oldV, newV)
	}

	if _, err := s.SendChannelMessage(ctx, orgID, channelID, callerID, "after rotation", uuid.Must(uuid.NewV7()).String(), "", "", ""); err != nil {
		t.Fatalf("SendChannelMessage (post-rotation): %v", err)
	}

	msgs, err := s.ChannelMessages(ctx, orgID, channelID, callerID, 0, 50)
	if err != nil {
		t.Fatalf("ChannelMessages: %v", err)
	}
	// CreateChannel posts its own "channel created" system notice as message 1;
	// only messages 2 and 3 are the ones this test cares about.
	if len(msgs) != 3 {
		t.Fatalf("got %d messages, want 3 (incl. the channel-created notice): %+v", len(msgs), msgs)
	}
	// Oldest-first wire contract.
	if msgs[1].Body != "before rotation" {
		t.Errorf("msgs[1].Body = %q, want %q", msgs[1].Body, "before rotation")
	}
	if msgs[2].Body != "after rotation" {
		t.Errorf("msgs[2].Body = %q, want %q", msgs[2].Body, "after rotation")
	}
}

// TestChannelStarredMessagesDecryptAcrossADEKRotation covers
// message_stars.go's ChannelStarredMessages, which this phase fixed with the
// identical pattern as ChannelMessages.
func TestChannelStarredMessagesDecryptAcrossADEKRotation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	orgID := uuid.Must(uuid.NewV7()).String()
	callerID := uuid.Must(uuid.NewV7()).String()

	channel, err := s.CreateChannel(ctx, orgID, callerID, "phase1-chan-"+uuid.Must(uuid.NewV7()).String()[:8], false, nil)
	if err != nil {
		t.Fatalf("CreateChannel: %v", err)
	}
	channelID := channel.ID
	preMsg, err := s.SendChannelMessage(ctx, orgID, channelID, callerID, "starred before rotation", uuid.Must(uuid.NewV7()).String(), "", "", "")
	if err != nil {
		t.Fatalf("SendChannelMessage (pre-rotation): %v", err)
	}
	if err := s.SetMessageStar(ctx, orgID, callerID, preMsg.MessageID, true, true); err != nil {
		t.Fatalf("SetMessageStar (pre-rotation): %v", err)
	}

	oldV, newV, err := s.RotateOrgDEK(ctx, orgID)
	if err != nil {
		t.Fatalf("RotateOrgDEK: %v", err)
	}
	if newV != oldV+1 {
		t.Fatalf("RotateOrgDEK: old=%d new=%d, want new = old + 1", oldV, newV)
	}

	postMsg, err := s.SendChannelMessage(ctx, orgID, channelID, callerID, "starred after rotation", uuid.Must(uuid.NewV7()).String(), "", "", "")
	if err != nil {
		t.Fatalf("SendChannelMessage (post-rotation): %v", err)
	}
	if err := s.SetMessageStar(ctx, orgID, callerID, postMsg.MessageID, true, true); err != nil {
		t.Fatalf("SetMessageStar (post-rotation): %v", err)
	}

	starred, err := s.ChannelStarredMessages(ctx, orgID, channelID, callerID)
	if err != nil {
		t.Fatalf("ChannelStarredMessages: %v", err)
	}
	if len(starred) != 2 {
		t.Fatalf("got %d starred messages, want 2: %+v", len(starred), starred)
	}
	byID := map[string]string{}
	for _, m := range starred {
		byID[m.ID] = m.Body
	}
	if got := byID[preMsg.MessageID]; got != "starred before rotation" {
		t.Errorf("pre-rotation starred body = %q, want %q", got, "starred before rotation")
	}
	if got := byID[postMsg.MessageID]; got != "starred after rotation" {
		t.Errorf("post-rotation starred body = %q, want %q", got, "starred after rotation")
	}
}

// TestListMessagesDecryptAcrossADEKRotation covers receipts.go's ListMessages
// (DM backfill) — the gap hydrate.go's own comment flagged: this REST
// backfill endpoint decrypted per-row inside the SELECT's tx until this phase.
func TestListMessagesDecryptAcrossADEKRotation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	orgID := uuid.Must(uuid.NewV7()).String()
	callerID := uuid.Must(uuid.NewV7()).String()
	peerID := uuid.Must(uuid.NewV7()).String()
	seedUser(t, s, orgID, callerID, "caller-"+callerID[:8], "Caller")
	seedUser(t, s, orgID, peerID, "peer-"+peerID[:8], "Peer")

	if _, err := s.SendMessage(ctx, orgID, callerID, peerID, "dm before rotation", uuid.Must(uuid.NewV7()).String(), SendOptions{}); err != nil {
		t.Fatalf("SendMessage (pre-rotation): %v", err)
	}

	oldV, newV, err := s.RotateOrgDEK(ctx, orgID)
	if err != nil {
		t.Fatalf("RotateOrgDEK: %v", err)
	}
	if newV != oldV+1 {
		t.Fatalf("RotateOrgDEK: old=%d new=%d, want new = old + 1", oldV, newV)
	}

	res, err := s.SendMessage(ctx, orgID, callerID, peerID, "dm after rotation", uuid.Must(uuid.NewV7()).String(), SendOptions{})
	if err != nil {
		t.Fatalf("SendMessage (post-rotation): %v", err)
	}

	msgs, err := s.ListMessages(ctx, orgID, callerID, res.ConversationID, 0, 50)
	if err != nil {
		t.Fatalf("ListMessages: %v", err)
	}
	if len(msgs) != 2 {
		t.Fatalf("got %d messages, want 2: %+v", len(msgs), msgs)
	}
	if msgs[0].Body != "dm before rotation" {
		t.Errorf("msgs[0].Body = %q, want %q", msgs[0].Body, "dm before rotation")
	}
	if msgs[1].Body != "dm after rotation" {
		t.Errorf("msgs[1].Body = %q, want %q", msgs[1].Body, "dm after rotation")
	}
}

// TestListThreadMessagesDecryptAcrossADEKRotation covers threads.go's
// ListThreadMessages, the other REST backfill endpoint hydrate.go's comment
// flagged as not yet using the warm-then-release split.
func TestListThreadMessagesDecryptAcrossADEKRotation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	orgID := uuid.Must(uuid.NewV7()).String()
	callerID := uuid.Must(uuid.NewV7()).String()
	peerID := uuid.Must(uuid.NewV7()).String()
	seedUser(t, s, orgID, callerID, "caller-"+callerID[:8], "Caller")
	seedUser(t, s, orgID, peerID, "peer-"+peerID[:8], "Peer")

	root, err := s.SendMessage(ctx, orgID, callerID, peerID, "thread root", uuid.Must(uuid.NewV7()).String(), SendOptions{})
	if err != nil {
		t.Fatalf("SendMessage (thread root): %v", err)
	}
	if root.ThreadID == "" {
		t.Fatalf("SendMessage did not start a thread: %+v", root)
	}

	if _, err := s.ReplyToThread(ctx, orgID, peerID, root.ThreadID, root.MessageID,
		"reply before rotation", uuid.Must(uuid.NewV7()).String(), ""); err != nil {
		t.Fatalf("ReplyToThread (pre-rotation): %v", err)
	}

	oldV, newV, err := s.RotateOrgDEK(ctx, orgID)
	if err != nil {
		t.Fatalf("RotateOrgDEK: %v", err)
	}
	if newV != oldV+1 {
		t.Fatalf("RotateOrgDEK: old=%d new=%d, want new = old + 1", oldV, newV)
	}

	if _, err := s.ReplyToThread(ctx, orgID, peerID, root.ThreadID, root.MessageID,
		"reply after rotation", uuid.Must(uuid.NewV7()).String(), ""); err != nil {
		t.Fatalf("ReplyToThread (post-rotation): %v", err)
	}

	msgs, err := s.ListThreadMessages(ctx, orgID, callerID, root.ThreadID, 0, 50)
	if err != nil {
		t.Fatalf("ListThreadMessages: %v", err)
	}
	// ListThreadMessages orders newest-first (seq DESC) and includes the
	// thread root itself: after rotation, before rotation, root.
	if len(msgs) != 3 {
		t.Fatalf("got %d thread messages, want 3 (incl. the root): %+v", len(msgs), msgs)
	}
	if msgs[0].Body != "reply after rotation" {
		t.Errorf("msgs[0].Body = %q, want %q", msgs[0].Body, "reply after rotation")
	}
	if msgs[1].Body != "reply before rotation" {
		t.Errorf("msgs[1].Body = %q, want %q", msgs[1].Body, "reply before rotation")
	}
	if msgs[2].Body != "thread root" {
		t.Errorf("msgs[2].Body = %q, want %q", msgs[2].Body, "thread root")
	}
}

// TestListUnresolvedDeadLettersDecryptsAcrossOrgsAndADEKRotation covers
// consumer_dead_letters.go's ListUnresolvedDeadLetters, including the
// multi-org batch case (rows here can legitimately span more than one org,
// same hazard HydrateMessages already handles).
func TestListUnresolvedDeadLettersDecryptsAcrossOrgsAndADEKRotation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	consumer := "phase1-test-consumer-" + uuid.Must(uuid.NewV7()).String()
	orgA := uuid.Must(uuid.NewV7()).String()
	orgB := uuid.Must(uuid.NewV7()).String()

	var nextOffset int64
	parkPayload := func(orgID, consumer, payload string) error {
		offset := nextOffset
		nextOffset++
		return s.withBypass(ctx, func(tx pgx.Tx) error {
			enc, err := s.crypto.Encrypt(ctx, tx, orgID, payload)
			if err != nil {
				return err
			}
			_, err = tx.Exec(ctx, `
				INSERT INTO consumer_dead_letters
					(id, consumer, topic, kafka_partition, kafka_offset, org_id, reason, error, attempts, payload_enc, payload_sha256, first_failed_at, quarantined_at)
				VALUES ($1, $2, 'test-topic', 0, $3, $4, 'test', 'test error', 1, $5, $6, now(), now())`,
				uuid.Must(uuid.NewV7()).String(), consumer, offset, orgID, enc, fmt.Sprintf("%x", sha256.Sum256([]byte(payload))))
			return err
		})
	}

	if err := parkPayload(orgA, consumer, "org A before rotation"); err != nil {
		t.Fatalf("park orgA pre-rotation: %v", err)
	}
	if err := parkPayload(orgB, consumer, "org B before rotation"); err != nil {
		t.Fatalf("park orgB pre-rotation: %v", err)
	}

	for _, orgID := range []string{orgA, orgB} {
		oldV, newV, err := s.RotateOrgDEK(ctx, orgID)
		if err != nil {
			t.Fatalf("RotateOrgDEK(%s): %v", orgID, err)
		}
		if newV != oldV+1 {
			t.Fatalf("RotateOrgDEK(%s): old=%d new=%d, want new = old + 1", orgID, oldV, newV)
		}
	}

	if err := parkPayload(orgA, consumer, "org A after rotation"); err != nil {
		t.Fatalf("park orgA post-rotation: %v", err)
	}
	if err := parkPayload(orgB, consumer, "org B after rotation"); err != nil {
		t.Fatalf("park orgB post-rotation: %v", err)
	}

	letters, err := s.ListUnresolvedDeadLetters(ctx, consumer, 50)
	if err != nil {
		t.Fatalf("ListUnresolvedDeadLetters: %v", err)
	}
	if len(letters) != 4 {
		t.Fatalf("got %d dead letters, want 4: %+v", len(letters), letters)
	}
	bodies := map[string]bool{}
	for _, l := range letters {
		bodies[string(l.Payload)] = true
	}
	for _, want := range []string{
		"org A before rotation", "org A after rotation",
		"org B before rotation", "org B after rotation",
	} {
		if !bodies[want] {
			t.Errorf("missing decrypted payload %q among %v", want, bodies)
		}
	}
}

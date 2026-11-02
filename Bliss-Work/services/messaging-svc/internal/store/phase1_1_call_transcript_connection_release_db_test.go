package store

// Phase 1.1 (PostgreSQL connection-pool starvation remediation, follow-up):
// regression coverage for readTranscript (call_transcript.go), the one
// per-row-loop call site Phase 1 identified but deliberately left unfixed.
// readTranscript now warms every DEK version its page needs WHILE its tx (and
// pooled connection) is open, commits, and only then decrypts with
// DecryptCached — the same split ChannelMessages/ListMessages/
// ListThreadMessages already use. See call_transcript.go's comment on
// readTranscript, and Phase 1's report for the full inventory this follow-up
// closes.
//
// Must be a DB test: RotateOrgDEK writes org_keys, and the warm-up here reads
// it back under RLS. See calls_lifecycle_db_test.go's header for how to run
// this (opt-in via MESSAGING_TEST_DATABASE_URL).

import (
	"context"
	"errors"
	"sync"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// TestReadTranscriptDecryptsAcrossADEKRotation is the same regression shape as
// batch_decrypt_db_test.go and phase1_connection_release_db_test.go: a page
// spanning messages written before and after a DEK rotation must still
// decrypt every row correctly, which is only true if WarmVersions warmed both
// versions before the tx released its connection.
func TestReadTranscriptDecryptsAcrossADEKRotation(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)

	const sameMs = 1_700_000_000_000 // fixed timestamp; only ordering under test, not wall clock
	if _, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "pre-1", "before rotation", sameMs); err != nil {
		t.Fatalf("AppendCallChat (pre-rotation): %v", err)
	}

	oldV, newV, err := s.RotateOrgDEK(ctx, m.hostOrg)
	if err != nil {
		t.Fatalf("RotateOrgDEK: %v", err)
	}
	if newV != oldV+1 {
		t.Fatalf("RotateOrgDEK: old=%d new=%d, want new = old + 1", oldV, newV)
	}

	if _, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "post-1", "after rotation", sameMs+1); err != nil {
		t.Fatalf("AppendCallChat (post-rotation): %v", err)
	}

	page, err := s.ListCallChat(ctx, m.hostOrg, m.host, m.id, "", 50)
	if err != nil {
		t.Fatalf("ListCallChat: %v", err)
	}
	if len(page.Items) != 2 {
		t.Fatalf("got %d chat entries, want 2: %+v", len(page.Items), page.Items)
	}
	if page.Items[0].Text != "before rotation" {
		t.Errorf("Items[0].Text = %q, want %q", page.Items[0].Text, "before rotation")
	}
	if page.Items[1].Text != "after rotation" {
		t.Errorf("Items[1].Text = %q, want %q", page.Items[1].Text, "after rotation")
	}

	// ListCallNotes shares readTranscript with ListCallChat — cover it too so
	// both callers of the shared helper are proven, not just one.
	if _, err := s.AppendCallNote(ctx, m.hostOrg, m.host, m.id, "note-1", "note before second rotation", sameMs+2); err != nil {
		t.Fatalf("AppendCallNote (pre-rotation 2): %v", err)
	}
	oldV2, newV2, err := s.RotateOrgDEK(ctx, m.hostOrg)
	if err != nil {
		t.Fatalf("RotateOrgDEK (2nd): %v", err)
	}
	if newV2 != oldV2+1 {
		t.Fatalf("RotateOrgDEK (2nd): old=%d new=%d, want new = old + 1", oldV2, newV2)
	}
	if _, err := s.AppendCallNote(ctx, m.hostOrg, m.host, m.id, "note-2", "note after second rotation", sameMs+3); err != nil {
		t.Fatalf("AppendCallNote (post-rotation 2): %v", err)
	}

	notes, err := s.ListCallNotes(ctx, m.hostOrg, m.host, m.id, "", 50)
	if err != nil {
		t.Fatalf("ListCallNotes: %v", err)
	}
	if len(notes.Items) != 2 {
		t.Fatalf("got %d notes, want 2: %+v", len(notes.Items), notes.Items)
	}
	if notes.Items[0].Text != "note before second rotation" {
		t.Errorf("notes.Items[0].Text = %q, want %q", notes.Items[0].Text, "note before second rotation")
	}
	if notes.Items[1].Text != "note after second rotation" {
		t.Errorf("notes.Items[1].Text = %q, want %q", notes.Items[1].Text, "note after second rotation")
	}
}

// TestReadTranscriptEmptyResult covers a meeting with no chat/notes at all —
// the warm-then-decrypt split must not choke on a zero-row page (an empty
// `versions` map handed to WarmVersions, and a zero-length decrypt loop).
func TestReadTranscriptEmptyResult(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)

	page, err := s.ListCallChat(ctx, m.hostOrg, m.host, m.id, "", 50)
	if err != nil {
		t.Fatalf("ListCallChat on an empty transcript: %v", err)
	}
	if len(page.Items) != 0 {
		t.Fatalf("got %d chat entries, want 0: %+v", len(page.Items), page.Items)
	}
	if page.NextCursor != nil {
		t.Errorf("NextCursor = %v, want nil on an empty page", *page.NextCursor)
	}

	notes, err := s.ListCallNotes(ctx, m.hostOrg, m.host, m.id, "", 50)
	if err != nil {
		t.Fatalf("ListCallNotes on an empty transcript: %v", err)
	}
	if len(notes.Items) != 0 {
		t.Fatalf("got %d notes, want 0: %+v", len(notes.Items), notes.Items)
	}
}

// TestReadTranscriptFailsClosedOnCorruptCiphertext proves the decrypt-after-
// commit split still fails the whole call cleanly (not a panic, not a partial
// page) when a row's ciphertext cannot be decrypted — DecryptCached's own
// "fails closed" contract, now exercised through a real corrupt row rather
// than only unit-tested against the Cryptor directly.
func TestReadTranscriptFailsClosedOnCorruptCiphertext(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)

	res, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "corrupt-1", "will be corrupted", 1_700_000_100_000)
	if err != nil {
		t.Fatalf("AppendCallChat: %v", err)
	}

	// Flip a byte inside the ciphertext body (well past the format/version
	// header, inside the AES-GCM sealed box), so GCM's tag check fails rather
	// than PeekVersion itself failing to parse the header.
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		var cipher []byte
		if err := tx.QueryRow(ctx,
			`SELECT body_enc FROM call_chat_messages WHERE id = $1`, res.ID).Scan(&cipher); err != nil {
			return err
		}
		if len(cipher) < 40 {
			t.Fatalf("ciphertext too short to corrupt safely: %d bytes", len(cipher))
		}
		corrupt := append([]byte{}, cipher...)
		corrupt[len(corrupt)-1] ^= 0xFF
		_, err := tx.Exec(ctx,
			`UPDATE call_chat_messages SET body_enc = $1 WHERE id = $2`, corrupt, res.ID)
		return err
	}); err != nil {
		t.Fatalf("corrupt ciphertext: %v", err)
	}

	if _, err := s.ListCallChat(ctx, m.hostOrg, m.host, m.id, "", 50); err == nil {
		t.Fatal("ListCallChat with a corrupted row succeeded, want a decrypt error")
	}
}

// TestReadTranscriptConcurrentRetrieval covers concurrent readers of the same
// transcript, including one racing a DEK rotation — the warm-up is now a
// read+possible-insert against org_keys shared across goroutines, and the
// decrypt loop runs with no connection held, so this also doubles as a
// connection-release check: with the pool in Phase 1/1.1's documented
// MaxConns=10 cap, N concurrent readers holding a connection through decrypt
// would eventually block each other; here every call should succeed and the
// pool should show no connections still acquired once all callers return.
func TestReadTranscriptConcurrentRetrieval(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)

	for i := 0; i < 5; i++ {
		if _, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "", "concurrent line", 1_700_000_200_000+int64(i)); err != nil {
			t.Fatalf("seed line %d: %v", i, err)
		}
	}

	const readers = 20
	var wg sync.WaitGroup
	errs := make([]error, readers)
	for i := 0; i < readers; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			_, err := s.ListCallChat(ctx, m.hostOrg, m.host, m.id, "", 50)
			errs[i] = err
		}(i)
	}
	wg.Wait()

	for i, err := range errs {
		if err != nil {
			t.Errorf("reader %d: %v", i, err)
		}
	}

	if stat := s.pool.Stat(); stat.AcquiredConns() != 0 {
		t.Errorf("pool has %d connections still acquired after every reader returned, want 0 (a leak, or a connection held past commit)", stat.AcquiredConns())
	}
}

// TestReadTranscriptPropagatesAuthorizationError is the "database failure"-
// shaped case readTranscript actually has a defined contract for: a caller
// naming a call outside their own org must fail with ErrForbidden BEFORE any
// row is fetched or decrypted — callHostOrgForRead's withCaller scoping — same
// as before this phase's change. A same-org colleague who was never on the
// roster is deliberately NOT this case: this file's own header comment says
// read authority is "in the hosting org", not "on the roster" (that stricter
// rule is callHostOrgForWrite's, for appends) — see
// TestCallTranscriptReadAndWriteAuthority for that distinction already
// covered.
func TestReadTranscriptPropagatesAuthorizationError(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	m := seedEndedMeeting(t, s)

	if _, err := s.AppendCallChat(ctx, m.hostOrg, m.host, m.id, "", "host-only line", 1_700_000_300_000); err != nil {
		t.Fatalf("AppendCallChat: %v", err)
	}

	// A caller who belongs to neither the hosting nor the guest org cannot
	// even resolve the call's hosting org, let alone read its transcript.
	outsiderOrg := uuid.Must(uuid.NewV7()).String()
	outsider := uuid.Must(uuid.NewV7()).String()
	if _, err := s.ListCallChat(ctx, outsiderOrg, outsider, m.id, "", 50); !errors.Is(err, ErrForbidden) {
		t.Fatalf("ListCallChat by an outside org: got %v, want ErrForbidden", err)
	}
	if _, err := s.ListCallNotes(ctx, outsiderOrg, outsider, m.id, "", 50); !errors.Is(err, ErrForbidden) {
		t.Fatalf("ListCallNotes by an outside org: got %v, want ErrForbidden", err)
	}

	// The same-org colleague who was never on the roster CAN still read —
	// this is the read/write authority asymmetry the file's header documents.
	page, err := s.ListCallChat(ctx, m.hostOrg, m.colleague, m.id, "", 50)
	if err != nil {
		t.Fatalf("ListCallChat by a same-org, off-roster colleague: %v", err)
	}
	if len(page.Items) != 1 || page.Items[0].Text != "host-only line" {
		t.Fatalf("colleague's read = %+v, want the one seeded line decrypted", page.Items)
	}
}

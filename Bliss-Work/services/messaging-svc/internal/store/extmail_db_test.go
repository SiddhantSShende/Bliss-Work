package store

// External-mail storage against a real Postgres with RLS enforced. Opt-in via
// MESSAGING_TEST_DATABASE_URL — see lifecycleStore in calls_lifecycle_db_test.go.

import (
	"bytes"
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// allProviders: these tests are about leasing, not plans (see extmail_entitle_db_test.go).
var allProviders = ClaimGate{FreeProviders: []string{"imap", "gmail", "microsoft"}}

func extAcctInput(org, user, email string) CreateExtAccountInput {
	return CreateExtAccountInput{
		OrgID: org, UserID: user, Provider: "imap", AuthKind: "password", Email: email,
		Username: email, Secret: "hunter2-very-secret", DisplayName: "Test",
		IMAPHost: "imap.example.com", IMAPPort: 993, IMAPSecurity: "tls",
		SMTPHost: "smtp.example.com", SMTPPort: 465, SMTPSecurity: "tls",
	}
}

func TestExtAccount_IsolationAndCiphertext(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgA, orgB, alice, bob := newID(), newID(), newID(), newID()

	a, err := s.CreateExtAccount(ctx, extAcctInput(orgA, alice, "Alice@Example.com"))
	if err != nil {
		t.Fatal(err)
	}
	if a.Email != "alice@example.com" || a.RetentionDays != 90 || a.Status != "active" {
		t.Fatalf("%+v", a)
	}

	// Nothing identifying or secret is stored in the clear.
	var email, user, secret []byte
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT email_enc, username_enc, secret_enc FROM ext_mail_accounts WHERE id=$1`, a.ID).Scan(&email, &user, &secret)
	}); err != nil {
		t.Fatal(err)
	}
	for name, b := range map[string][]byte{"email": email, "username": user, "secret": secret} {
		if len(b) < 16 || bytes.Contains(b, []byte("alice")) || bytes.Contains(b, []byte("hunter2")) {
			t.Fatalf("%s column is not ciphertext: %q", name, b)
		}
	}

	// Same org, different member: invisible, and indistinguishable from "no such id".
	if _, err := s.GetExtAccount(ctx, orgA, bob, a.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("colleague read: want ErrNotFound, got %v", err)
	}
	if err := s.DeleteExtAccount(ctx, orgA, bob, a.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("colleague delete: want ErrNotFound, got %v", err)
	}
	if err := s.UpdateExtAccountSettings(ctx, orgA, bob, a.ID, nil, new(bool)); !errors.Is(err, ErrNotFound) {
		t.Fatalf("colleague update: want ErrNotFound, got %v", err)
	}
	if l, _ := s.ListExtAccounts(ctx, orgA, bob); len(l) != 0 {
		t.Fatalf("colleague list: %+v", l)
	}
	// Other org entirely: RLS.
	if _, err := s.GetExtAccount(ctx, orgB, alice, a.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("cross-org read: want ErrNotFound, got %v", err)
	}
	// And raw SQL under org B's GUC sees no rows at all.
	var n int
	_ = s.withOrg(ctx, orgB, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM ext_mail_accounts`).Scan(&n)
	})
	if n != 0 {
		t.Fatalf("RLS leak: org B sees %d account(s)", n)
	}
	// Owner still sees it.
	if got, err := s.GetExtAccount(ctx, orgA, alice, a.ID); err != nil || got.Email != "alice@example.com" {
		t.Fatalf("%+v %v", got, err)
	}
}

func TestExtAccount_DuplicateAndLimit(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org, user := newID(), newID()
	if _, err := s.CreateExtAccount(ctx, extAcctInput(org, user, "me@example.com")); err != nil {
		t.Fatal(err)
	}
	if _, err := s.CreateExtAccount(ctx, extAcctInput(org, user, "ME@example.com")); !errors.Is(err, ErrExtAccountExists) {
		t.Fatalf("want ErrExtAccountExists, got %v", err)
	}
	// A colleague may connect the same address — they are a different owner.
	if _, err := s.CreateExtAccount(ctx, extAcctInput(org, newID(), "me@example.com")); err != nil {
		t.Fatalf("different owner: %v", err)
	}
	for i := 1; i < MaxExtAccountsPerUser; i++ {
		if _, err := s.CreateExtAccount(ctx, extAcctInput(org, user, "x"+uuid.NewString()[:8]+"@example.com")); err != nil {
			t.Fatalf("account %d: %v", i, err)
		}
	}
	if _, err := s.CreateExtAccount(ctx, extAcctInput(org, user, "over@example.com")); !errors.Is(err, ErrExtAccountLimit) {
		t.Fatalf("want ErrExtAccountLimit, got %v", err)
	}
}

func TestExtAccount_ConcurrentConnectCannotExceedLimitOrDuplicate(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org, user := newID(), newID()
	var wg sync.WaitGroup
	var mu sync.Mutex
	ok := 0
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, err := s.CreateExtAccount(ctx, extAcctInput(org, user, "same@example.com")); err == nil {
				mu.Lock()
				ok++
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	if ok != 1 {
		t.Fatalf("%d concurrent connects of one address succeeded, want exactly 1", ok)
	}
}

func seedFolder(t *testing.T, s *Store, org string, acct *ExtAccount) *ExtFolder {
	t.Helper()
	f, err := s.UpsertExtFolder(context.Background(), org, acct.ID, "INBOX", "inbox")
	if err != nil {
		t.Fatal(err)
	}
	return f
}

func TestExtMessages_IdempotentIngestAndFlags(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org, user := newID(), newID()
	acct, _ := s.CreateExtAccount(ctx, extAcctInput(org, user, "me@example.com"))
	f := seedFolder(t, s, org, acct)

	// Re-listing a folder keeps one row and its mirrored flag.
	f2, _ := s.UpsertExtFolder(ctx, org, acct.ID, "INBOX", "inbox")
	if f2.ID != f.ID || !f2.Mirrored {
		t.Fatalf("folder upsert not idempotent: %+v vs %+v", f, f2)
	}

	now := time.Now().UTC().Truncate(time.Second)
	msg := ExtMessageIn{
		UID: 7, UIDValidity: 42, RFCMessageID: "m1@example.org", FromAddr: "bob@example.org", FromName: "Bob",
		To: []ExtAddr{{Address: "me@example.com"}}, Subject: "Quarterly numbers", Snippet: "see attached",
		BodyText: "secret body text", BodyState: "full", ReceivedAt: now, Size: 1234,
		Attachments: []ExtAttachmentIn{{PartPath: "2", Filename: "q3.xlsx", ContentType: "application/vnd.ms-excel", Size: 99, Encoding: "base64"}},
	}
	n, err := s.UpsertExtMessages(ctx, org, acct.ID, user, f.ID, []ExtMessageIn{msg})
	if err != nil || n != 1 {
		t.Fatalf("first ingest: n=%d err=%v", n, err)
	}
	msg.Flags.Read = true
	msg.Subject = "CHANGED — must not overwrite"
	n, err = s.UpsertExtMessages(ctx, org, acct.ID, user, f.ID, []ExtMessageIn{msg})
	if err != nil || n != 0 {
		t.Fatalf("re-ingest: n=%d err=%v (want 0 new)", n, err)
	}

	var cnt, atts int
	var subj []byte
	var read bool
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_ = tx.QueryRow(ctx, `SELECT count(*) FROM ext_mail_messages WHERE folder_id=$1`, f.ID).Scan(&cnt)
		_ = tx.QueryRow(ctx, `SELECT count(*) FROM ext_mail_attachments`).Scan(&atts)
		return tx.QueryRow(ctx, `SELECT subject_enc, is_read FROM ext_mail_messages WHERE folder_id=$1`, f.ID).Scan(&subj, &read)
	})
	if cnt != 1 || !read {
		t.Fatalf("rows=%d read=%v", cnt, read)
	}
	if bytes.Contains(subj, []byte("Quarterly")) {
		t.Fatal("subject stored in clear")
	}
	if got, _ := s.crypto.DecryptCached(org, subj); got != "Quarterly numbers" {
		t.Fatalf("re-ingest rewrote the body: %q", got)
	}
	_ = atts

	// Flag change from another client.
	if err := s.UpdateExtFlags(ctx, org, f.ID, 42, map[uint32]ExtFlags{7: {Read: false, Starred: true}}); err != nil {
		t.Fatal(err)
	}
	local, _ := s.ExtLocalUIDs(ctx, org, f.ID, 42, now.Add(-time.Hour))
	if fl := local[7]; fl.Read || !fl.Starred {
		t.Fatalf("flags %+v", fl)
	}
	// A different UIDVALIDITY is a different universe.
	if l, _ := s.ExtLocalUIDs(ctx, org, f.ID, 43, now.Add(-time.Hour)); len(l) != 0 {
		t.Fatalf("stale validity visible: %v", l)
	}
	// Window excludes older rows from deletion detection.
	if l, _ := s.ExtLocalUIDs(ctx, org, f.ID, 42, now.Add(time.Hour)); len(l) != 0 {
		t.Fatalf("window not applied: %v", l)
	}

	// Server-side delete / UIDVALIDITY reset.
	if n, _ := s.DeleteExtMessages(ctx, org, f.ID, 42, []uint32{7}); n != 1 {
		t.Fatalf("delete n=%d", n)
	}
	_, _ = s.UpsertExtMessages(ctx, org, acct.ID, user, f.ID, []ExtMessageIn{msg})
	if err := s.ResetExtFolder(ctx, org, f.ID); err != nil {
		t.Fatal(err)
	}
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_ = tx.QueryRow(ctx, `SELECT count(*) FROM ext_mail_messages WHERE folder_id=$1`, f.ID).Scan(&cnt)
		return tx.QueryRow(ctx, `SELECT count(*) FROM ext_mail_attachments WHERE message_id NOT IN (SELECT id FROM ext_mail_messages)`).Scan(&atts)
	})
	if cnt != 0 || atts != 0 {
		t.Fatalf("reset left rows: msgs=%d orphan atts=%d", cnt, atts)
	}
}

func TestExtRetentionPruneIsLocalAndDisconnectCascades(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org, user := newID(), newID()
	acct, _ := s.CreateExtAccount(ctx, extAcctInput(org, user, "me@example.com"))
	f := seedFolder(t, s, org, acct)
	now := time.Now().UTC()
	mk := func(uid uint32, age time.Duration) ExtMessageIn {
		return ExtMessageIn{UID: uid, UIDValidity: 1, FromAddr: "a@b.com", Subject: "s", BodyState: "full", ReceivedAt: now.Add(-age),
			Attachments: []ExtAttachmentIn{{PartPath: "2", Filename: "f", ContentType: "text/plain"}}}
	}
	_, err := s.UpsertExtMessages(ctx, org, acct.ID, user, f.ID, []ExtMessageIn{mk(1, 200*24*time.Hour), mk(2, 100*24*time.Hour), mk(3, time.Hour)})
	if err != nil {
		t.Fatal(err)
	}
	n, err := s.PruneExtMessages(ctx, org, acct.ID, now.AddDate(0, 0, -90))
	if err != nil || n != 2 {
		t.Fatalf("pruned %d err %v, want 2", n, err)
	}
	local, _ := s.ExtLocalUIDs(ctx, org, f.ID, 1, now.AddDate(-1, 0, 0))
	if len(local) != 1 || local[3] == (ExtFlags{Read: true}) {
		t.Fatalf("survivors %v", local)
	}

	run, _ := s.StartExtSyncRun(ctx, org, acct.ID)
	_ = s.FinishExtSyncRun(ctx, org, run, "ok", "", ExtSyncCounts{New: 1})

	if err := s.DeleteExtAccount(ctx, org, user, acct.ID); err != nil {
		t.Fatal(err)
	}
	var left int
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT (SELECT count(*) FROM ext_mail_accounts WHERE id=$1) + (SELECT count(*) FROM ext_mail_folders WHERE account_id=$1)
			+ (SELECT count(*) FROM ext_mail_messages WHERE account_id=$1) + (SELECT count(*) FROM ext_mail_sync_runs WHERE account_id=$1)`, acct.ID).Scan(&left)
	})
	if left != 0 {
		t.Fatalf("disconnect left %d rows", left)
	}
}

func TestExtClaim_DisjointLeasedFencedAndRecovered(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	// Make this test's accounts the only due ones: park everything else first.
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET next_sync_at = now() + interval '1 day'`)
		return err
	})
	var ids []string
	for i := 0; i < 6; i++ {
		a, err := s.CreateExtAccount(ctx, extAcctInput(org, newID(), "u"+uuid.NewString()[:8]+"@example.com"))
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, a.ID)
	}

	var wg sync.WaitGroup
	var mu sync.Mutex
	seen := map[string]string{}
	dups := 0
	for w := 0; w < 4; w++ {
		wg.Add(1)
		go func(w int) {
			defer wg.Done()
			name := "worker-" + string(rune('a'+w))
			got, err := s.ClaimExtAccounts(ctx, name, 3, time.Minute, allProviders)
			if err != nil {
				t.Error(err)
				return
			}
			mu.Lock()
			for _, a := range got {
				if _, dup := seen[a.ID]; dup {
					dups++
				}
				seen[a.ID] = name
				if a.Secret != "hunter2-very-secret" || a.Username == "" || a.OrgID != org {
					t.Errorf("claim did not decrypt credentials: %+v", a)
				}
			}
			mu.Unlock()
		}(w)
	}
	wg.Wait()
	if dups != 0 || len(seen) != 6 {
		t.Fatalf("claims: dups=%d distinct=%d want 0/6", dups, len(seen))
	}
	// Leased accounts are not offered again.
	if more, _ := s.ClaimExtAccounts(ctx, "late", 10, time.Minute, allProviders); len(more) != 0 {
		t.Fatalf("leased accounts re-claimed: %d", len(more))
	}

	// Finish is fenced: the wrong worker cannot settle it.
	id := ids[0]
	owner := seen[id]
	w := ExtAccountWork{ExtAccount: ExtAccount{ID: id}}
	if err := s.FinishExtAccount(ctx, w, "impostor", ExtSyncResult{Status: "active", OK: true}); !errors.Is(err, ErrExtLeaseLost) {
		t.Fatalf("want ErrExtLeaseLost, got %v", err)
	}
	if err := s.FinishExtAccount(ctx, w, owner, ExtSyncResult{Status: "needs_reauth", Detail: "auth_failed"}); err != nil {
		t.Fatal(err)
	}
	// needs_reauth accounts are never claimed again…
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET next_sync_at = now() - interval '1 minute' WHERE id = $1`, id)
		return err
	})
	if got, _ := s.ClaimExtAccounts(ctx, "late", 10, time.Minute, allProviders); len(got) != 0 {
		t.Fatalf("needs_reauth account was claimed: %+v", got[0].ID)
	}
	// …until the user re-credentials it.
	own, _ := s.ListExtAccounts(ctx, org, "") // no-op: just ensure no panic on empty owner
	_ = own
	var ownerID string
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT owner_user_id FROM ext_mail_accounts WHERE id=$1`, id).Scan(&ownerID)
	})
	if err := s.ReplaceExtAccountSecret(ctx, org, ownerID, id, "new-password"); err != nil {
		t.Fatal(err)
	}
	got, _ := s.ClaimExtAccounts(ctx, "late", 10, time.Minute, allProviders)
	if len(got) != 1 || got[0].ID != id || got[0].Secret != "new-password" {
		t.Fatalf("re-credentialed account not claimed with new secret: %+v", got)
	}

	// A crashed worker's lease expires and the account is recovered.
	_ = s.withBypass(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET lease_until = now() - interval '1 second' WHERE id = $1`, ids[1])
		return err
	})
	if got, _ := s.ClaimExtAccounts(ctx, "rescuer", 10, time.Minute, allProviders); len(got) != 1 || got[0].ID != ids[1] {
		t.Fatalf("expired lease not recovered: %+v", got)
	}
}

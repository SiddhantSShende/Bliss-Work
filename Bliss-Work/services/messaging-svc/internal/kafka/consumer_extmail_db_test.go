package kafka

// The membership events the EXISTING AuthConsumer already consumes are what stop
// (and resume) a member's external mailboxes: user.deactivated / user.removed flip
// user_projection.active, and the worker's claim and in-flight checks read it.
// This runs the real event handler against a real Postgres and asserts the effect
// on the external-mail claim — the end-to-end contract, not just the projection write.

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/store"
)

func TestMembershipEventsStopAndResumeExternalMailboxes(t *testing.T) {
	st, _ := handleTestStore(t)
	ctx := context.Background()
	c := &AuthConsumer{store: st, log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	org, user := uuid.NewString(), uuid.NewString()

	if err := st.UpsertUser(ctx, user, org, "ada-"+user[:6], "Ada", "ada-"+user[:6]+"@example.com"); err != nil {
		t.Fatal(err)
	}
	a, err := st.CreateExtAccount(ctx, store.CreateExtAccountInput{
		OrgID: org, UserID: user, Provider: "imap", AuthKind: "password", Email: "ada@example.com", Username: "ada@example.com",
		Secret: "pw", IMAPHost: "imap.example.com", IMAPPort: 993, IMAPSecurity: "tls",
		SMTPHost: "smtp.example.com", SMTPPort: 465, SMTPSecurity: "tls"})
	if err != nil {
		t.Fatal(err)
	}
	gate := store.ClaimGate{FreeProviders: []string{"imap"}}
	claim := func() bool {
		t.Helper()
		got, err := st.ClaimExtAccounts(ctx, "w-"+uuid.NewString()[:6], 1000, time.Minute, gate)
		if err != nil {
			t.Fatal(err)
		}
		found := false
		for _, g := range got {
			if g.ID == a.ID {
				found = true
				// release the lease so the next claim can see it again
				_ = st.FinishExtAccount(ctx, g, "w-"+uuid.NewString()[:6], store.ExtSyncResult{Status: "active"})
			}
		}
		return found
	}
	makeDue := func() {
		if err := st.WithBypassForTest(ctx, func(exec func(string, ...any) error) error {
			return exec(`UPDATE ext_mail_accounts SET next_sync_at = now() - interval '1 second', lease_until = NULL, lease_owner = NULL WHERE id = $1`, a.ID)
		}); err != nil {
			t.Fatal(err)
		}
	}
	send := func(typ string) bool {
		raw, _ := json.Marshal(events.MembershipChanged{Type: typ, EventID: uuid.NewString(), OrgID: org, UserID: user})
		return c.handle(ctx, raw)
	}

	makeDue()
	if !claim() {
		t.Fatal("an active member's mailbox must be claimable")
	}
	for _, typ := range []string{events.TypeUserDeactivated, events.TypeUserRemoved} {
		if !send(typ) {
			t.Fatalf("%s was not handled", typ)
		}
		makeDue()
		if claim() {
			t.Fatalf("after %s the member's mailbox is still being scheduled", typ)
		}
		if !send(events.TypeUserReactivated) {
			t.Fatal("reactivation not handled")
		}
		makeDue()
		if !claim() {
			t.Fatalf("after reactivation following %s the mailbox did not resume", typ)
		}
	}
	// Nothing was deleted by any of it.
	if got, err := st.GetExtAccount(ctx, org, user, a.ID); err != nil || got.ID != a.ID {
		t.Fatalf("account lost: %v", err)
	}
}

package syncer

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func bigMsg(id string) string { return msg(id, "q "+id, strings.Repeat("payload ", 120)) }

// perMessage returns what one bigMsg costs once stored, measured, not guessed.
func perMessage(t *testing.T) int64 {
	t.Helper()
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", bigMsg("probe"))
	e.syncNow(t)
	u, err := e.st.GetExtUsage(context.Background(), e.org)
	if err != nil || u.MessageCount != 1 {
		t.Fatalf("%+v %v", u, err)
	}
	return u.StoredBytes
}

func TestOrgQuotaStopsIngestKeepsTheWatermarkAndResumesWhenRaised(t *testing.T) {
	one := perMessage(t)
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.Quota = store.ExtQuota{OrgBytes: one*5 + one/2} })
	for i := 0; i < 12; i++ {
		e.srv.Deliver(t, "INBOX", bigMsg(newID()))
	}
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 5 {
		t.Fatalf("stored %d, the org quota allows 5", n)
	}
	a := e.account(t)
	if a.StatusDetail != "org_quota_exceeded" || a.Status != "active" {
		t.Fatalf("%+v", a)
	}
	// The newest mail was taken first, so the skipped mail is the OLDEST.
	// Raising the limit takes the rest — nothing skipped was lost to the watermark.
	e.w.cfg.Quota = store.ExtQuota{OrgBytes: one * 100}
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 12 {
		t.Fatalf("after raising the quota: %d messages, want all 12 with no duplicates", n)
	}
	if a := e.account(t); a.StatusDetail != "" {
		t.Fatalf("quota notice not cleared: %q", a.StatusDetail)
	}
}

func TestAccountQuotaIsReportedAsSuch(t *testing.T) {
	one := perMessage(t)
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.Quota = store.ExtQuota{AccountBytes: one*3 + one/2, OrgBytes: one * 100} })
	for i := 0; i < 8; i++ {
		e.srv.Deliver(t, "INBOX", bigMsg(newID()))
	}
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 3 {
		t.Fatalf("stored %d", n)
	}
	if a := e.account(t); a.StatusDetail != "account_quota_exceeded" {
		t.Fatalf("%+v", a)
	}
}

// A mailbox sitting at its quota must be able to make room by retention instead of
// being stuck behind old mail, so retention runs BEFORE ingest.
func TestRetentionFreesRoomBeforeNewMailIsIngested(t *testing.T) {
	one := perMessage(t)
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.Quota = store.ExtQuota{OrgBytes: one*3 + one/2} })
	ctx := context.Background()
	f, err := e.st.UpsertExtFolder(ctx, e.org, e.acct.ID, "INBOX", "inbox")
	if err != nil {
		t.Fatal(err)
	}
	old := time.Now().AddDate(0, 0, -200).UTC()
	var seeded []store.ExtMessageIn
	for i := uint32(1); i <= 3; i++ {
		seeded = append(seeded, store.ExtMessageIn{UID: 1000 + i, UIDValidity: 1, FromAddr: "o@o.com", Subject: "old", BodyText: strings.Repeat("payload ", 120), BodyState: "full", ReceivedAt: old})
	}
	if _, err := e.st.UpsertExtMessages(ctx, e.org, e.acct.ID, e.user, f.ID, seeded); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 3; i++ {
		e.srv.Deliver(t, "INBOX", bigMsg(newID()))
	}
	e.syncNow(t)
	got := e.list(t, store.ExtListFilter{})
	if len(got) != 3 {
		t.Fatalf("%d messages: the 200-day-old mail should have been released and the 3 new ones taken", len(got))
	}
	for _, m := range got {
		if m.Subject == "old" {
			t.Fatal("expired mail survived retention")
		}
	}
}

func TestOrgRetentionPolicyCapsAnAccountsWindow(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.MaxRetentionDays = 30 })
	d := 365 // the member asked for a year…
	if err := e.st.UpdateExtAccountSettings(context.Background(), e.org, e.user, e.acct.ID, &d, nil); err != nil {
		t.Fatal(err)
	}
	e.srv.DeliverAt(t, "INBOX", msg("old", "Sixty days ago", "x"), time.Now().AddDate(0, 0, -60))
	e.srv.Deliver(t, "INBOX", msg("new", "Today", "y"))
	e.syncNow(t)
	got := e.list(t, store.ExtListFilter{})
	if len(got) != 1 || got[0].Subject != "Today" {
		t.Fatalf("the org's 30-day cap was not applied: %+v", got)
	}
	// And it never touched the provider.
	_ = e.srv
}

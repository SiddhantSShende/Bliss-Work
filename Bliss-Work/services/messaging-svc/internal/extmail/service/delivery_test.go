package service

// Outbound delivery reliability. The headline property is NOT "exactly once" (SMTP
// cannot offer that) but: the sender never retries by itself in the one situation
// where a retry could duplicate, it records exactly what the provider said, and it
// leaves the decision to provable facts or to the member.

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func messageIDOf(data string) string {
	for _, l := range strings.Split(data, "\r\n") {
		if strings.HasPrefix(l, "Message-ID:") {
			return strings.TrimSpace(strings.TrimPrefix(l, "Message-ID:"))
		}
	}
	return ""
}

func TestEverySendRecordsTheProvidersReplyAndAnAuditTrail(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	e.sender().RunOnce(ctx)
	st := status(t, e, id)
	if st.Status != "sent" || st.ProviderCode != 250 {
		t.Fatalf("%+v", st)
	}
	atts, err := e.st.ListExtSendAttempts(ctx, e.org, e.user, id)
	if err != nil || len(atts) != 1 || atts[0].Outcome != "sent" || atts[0].Code != 250 || !atts[0].DataSent || atts[0].Reply == "" {
		t.Fatalf("%+v %v", atts, err)
	}
	if other, _ := e.st.ListExtSendAttempts(ctx, e.org, newID(), id); len(other) != 0 {
		t.Fatal("another member can read a send's attempts")
	}
	rows, _ := e.st.ListExtAudit(ctx, e.org, 50)
	got := map[string]bool{}
	for _, r := range rows {
		got[r.Action] = true
	}
	for _, want := range []string{"send.queued", "send.sent"} {
		if !got[want] {
			t.Errorf("missing audit %q (have %v)", want, got)
		}
	}
}

func TestTheMessageIDIsStableAcrossRetries(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	e.smtp.ReplyToData(451, "later")
	x := e.sender()
	x.RunOnce(ctx)
	e.smtp.ReplyToData(0, "")
	makeOutgoingDue(t, e, id)
	x.RunOnce(ctx)
	msgs := e.smtp.Messages()
	if len(msgs) != 1 || !strings.Contains(messageIDOf(msgs[0].Data), "@example.com>") {
		t.Fatalf("%+v", msgs)
	}
	// The id recorded at queue time is the one that went out on the wire.
	var recorded string
	if err := e.st.ScanForTest(ctx, `SELECT message_id FROM ext_mail_outgoing WHERE id = $1`, []any{id}, &recorded); err != nil {
		t.Fatal(err)
	}
	if recorded == "" || recorded != messageIDOf(msgs[0].Data) {
		t.Fatalf("recorded %q vs wire %q", recorded, messageIDOf(msgs[0].Data))
	}
}

// THE case: the provider took the message, the verdict was lost.
func TestLostFinalReplyIsNeverRetriedAutomatically(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t) // a generic IMAP/SMTP account: no automatic Sent copy to check
	ctx := context.Background()
	e.smtp.DropAfterData.Store(true)
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	x := e.sender()
	x.RunOnce(ctx)

	st := status(t, e, id)
	if st.Status != "ambiguous" || st.Error != "outcome_unknown" {
		t.Fatalf("%+v", st)
	}
	if n := len(e.smtp.Messages()); n != 1 {
		t.Fatalf("server holds %d copies", n)
	}
	// However many times the worker runs, it never resends on its own.
	for i := 0; i < 3; i++ {
		makeOutgoingDue(t, e, id)
		x.RunOnce(ctx)
	}
	if n := len(e.smtp.Messages()); n != 1 || e.smtp.DataCalls() != 1 {
		t.Fatalf("an ambiguous send was retried: %d copies, %d DATA calls", n, e.smtp.DataCalls())
	}
	atts, _ := e.st.ListExtSendAttempts(ctx, e.org, e.user, id)
	if len(atts) != 1 || atts[0].Outcome != "ambiguous" || !atts[0].DataSent {
		t.Fatalf("%+v", atts)
	}

	// The member decides. Resend accepts the risk of a duplicate…
	if err := e.svc.ResolveSend(ctx, newID(), newID(), id, "resend"); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("a stranger resolved someone else's send: %v", err)
	}
	e.smtp.DropAfterData.Store(false)
	if err := e.svc.ResolveSend(ctx, e.org, e.user, id, "resend"); err != nil {
		t.Fatal(err)
	}
	x.RunOnce(ctx)
	if st := status(t, e, id); st.Status != "sent" || st.Resolution != "user_resend" {
		t.Fatalf("%+v", st)
	}
	if n := len(e.smtp.Messages()); n != 2 {
		t.Fatalf("expected the member's explicit resend to add a copy, got %d", n)
	}
	// Both copies carry the SAME Message-ID, so a receiver can de-duplicate.
	m := e.smtp.Messages()
	if messageIDOf(m[0].Data) == "" || messageIDOf(m[0].Data) != messageIDOf(m[1].Data) {
		t.Fatalf("Message-ID differs between copies: %q vs %q", messageIDOf(m[0].Data), messageIDOf(m[1].Data))
	}
	// A settled send cannot be "resolved" again.
	if err := e.svc.ResolveSend(ctx, e.org, e.user, id, "resend"); !errors.Is(err, store.ErrExtNotAmbiguous) {
		t.Fatalf("%v", err)
	}
	if err := e.svc.ResolveSend(ctx, e.org, e.user, id, "bogus"); !errors.Is(err, ErrBadRequest) {
		t.Fatalf("%v", err)
	}
}

func TestAmbiguousSendCanBeDiscardedAndItsBodyIsWiped(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	e.smtp.DropAfterData.Store(true)
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	e.sender().RunOnce(ctx)
	if err := e.svc.ResolveSend(ctx, e.org, e.user, id, "discard"); err != nil {
		t.Fatal(err)
	}
	if st := status(t, e, id); st.Status != "discarded" || st.Resolution != "user_discard" {
		t.Fatalf("%+v", st)
	}
	var raw int
	if err := e.st.ScanForTest(ctx, `SELECT octet_length(raw_enc) FROM ext_mail_outgoing WHERE id = $1`, []any{id}, &raw); err != nil || raw != 0 {
		t.Fatalf("raw=%d err=%v", raw, err)
	}
}

// A worker that dies after DATA began must leave 'ambiguous', not a re-claimable row.
func TestCrashAfterDataBeganIsAmbiguousButBeforeItIsSafelyRetried(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	crash := func(markData bool) string {
		id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
		w, err := e.st.ClaimExtOutgoing(ctx, 10, time.Minute)
		if err != nil {
			t.Fatal(err)
		}
		var mine *store.ExtOutgoingWork
		for i := range w {
			if w[i].ID == id {
				mine = &w[i]
			}
		}
		if mine == nil {
			t.Fatal("not claimed")
		}
		if markData {
			if err := e.st.MarkExtDataStarted(ctx, e.org, id, mine.Attempts); err != nil {
				t.Fatal(err)
			}
		}
		// …the worker dies here: lease expires with the row still 'sending'.
		_ = e.st.WithBypassForTest(ctx, func(exec func(string, ...any) error) error {
			return exec(`UPDATE ext_mail_outgoing SET lease_until = now() - interval '1 second' WHERE id = $1`, id)
		})
		return id
	}
	after := crash(true)
	before := crash(false)
	e.sender().RunOnce(ctx)

	if st := status(t, e, after); st.Status != "ambiguous" {
		t.Fatalf("crash after DATA: %+v (must be ambiguous, never re-sent)", st)
	}
	if st := status(t, e, before); st.Status != "sent" {
		t.Fatalf("crash before DATA: %+v (the server never had it: safe to send)", st)
	}
	if n := len(e.smtp.Messages()); n != 1 {
		t.Fatalf("%d copies: only the pre-DATA crash may be retried", n)
	}
}

// For providers that file a copy in Sent on acceptance (Gmail, Outlook), the lost
// verdict is recoverable by looking for the Message-ID there.
func TestReconciliationAgainstTheProvidersSentFolder(t *testing.T) {
	setupAuto := func(t *testing.T) *env {
		e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
		p := e.svc.PresetOverride[oauth.Microsoft]
		p.SentCopyAutomatic = true
		e.svc.PresetOverride["imap"] = p // treat this mailbox like Outlook for reconciliation
		e.connect(t)
		return e
	}
	t.Run("provider filed it in Sent: it was accepted, do not resend", func(t *testing.T) {
		e := setupAuto(t)
		ctx := context.Background()
		e.smtp.DropAfterData.Store(true)
		id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
		x := e.sender()
		x.ReconcileGrace = time.Millisecond
		x.RunOnce(ctx)
		if st := status(t, e, id); st.Status != "ambiguous" {
			t.Fatalf("%+v", st)
		}
		// What Gmail would do on acceptance: a copy appears in Sent carrying the Message-ID.
		e.imap.Deliver(t, "Sent", e.smtp.Messages()[0].Data)
		time.Sleep(5 * time.Millisecond)
		x.RunOnce(ctx)
		st := status(t, e, id)
		if st.Status != "sent" || st.Resolution != "found_in_sent" {
			t.Fatalf("%+v", st)
		}
		if n := len(e.smtp.Messages()); n != 1 || e.smtp.DataCalls() != 1 {
			t.Fatalf("reconciliation resent a delivered message (%d copies)", n)
		}
	})
	t.Run("absent from Sent after the grace period: it was not accepted, safe to resend", func(t *testing.T) {
		e := setupAuto(t)
		ctx := context.Background()
		e.smtp.DropAfterData.Store(true)
		id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
		x := e.sender()
		x.ReconcileGrace = time.Millisecond
		x.RunOnce(ctx)
		e.smtp.DropAfterData.Store(false)
		time.Sleep(5 * time.Millisecond)
		x.RunOnce(ctx) // reconcile: not in Sent ⇒ requeue …
		x.RunOnce(ctx) // … and deliver
		st := status(t, e, id)
		if st.Status != "sent" || st.Resolution != "not_found_in_sent_retry" {
			t.Fatalf("%+v", st)
		}
	})
	t.Run("the grace period is respected", func(t *testing.T) {
		e := setupAuto(t)
		ctx := context.Background()
		e.smtp.DropAfterData.Store(true)
		id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
		x := e.sender() // default 2-minute grace
		x.RunOnce(ctx)
		x.RunOnce(ctx)
		if st := status(t, e, id); st.Status != "ambiguous" || e.smtp.DataCalls() != 1 {
			t.Fatalf("settled too early: %+v", st)
		}
	})
}

func TestUnentitledSendsAreHeldAndResumeWithoutLossOrDuplication(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())

	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: e.org, Plan: "free", Source: "auth-svc"}) // downgraded after queueing
	x := e.sender()
	x.RunOnce(ctx)
	st := status(t, e, id)
	if st.Status != "held" || st.Attempts != 0 {
		t.Fatalf("%+v (held, and a hold consumes no attempt)", st)
	}
	if e.smtp.DataCalls() != 0 {
		t.Fatal("a message was sent for an org that is not entitled")
	}
	// New sends are refused outright…
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "free", e.sendReq()); !errors.Is(err, ErrNotEntitled) {
		t.Fatalf("%v", err)
	}
	// …and the held one goes out, once, when the org is reinstated.
	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: e.org, Plan: "enterprise", Source: "auth-svc"})
	makeOutgoingDue(t, e, id)
	x.RunOnce(ctx)
	if st := status(t, e, id); st.Status != "sent" {
		t.Fatalf("%+v", st)
	}
	if n := len(e.smtp.Messages()); n != 1 {
		t.Fatalf("%d copies", n)
	}
	// A hold does not last forever.
	id2, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: e.org, Plan: "free", Source: "auth-svc"})
	_ = e.st.WithBypassForTest(ctx, func(exec func(string, ...any) error) error {
		return exec(`UPDATE ext_mail_outgoing SET created_at = now() - interval '2 days' WHERE id = $1`, id2)
	})
	x.RunOnce(ctx)
	if st := status(t, e, id2); st.Status != "failed" || st.Error != "not_entitled" {
		t.Fatalf("%+v", st)
	}
}

func TestConcurrentSendersNeverDeliverTheSameMessageTwice(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	for i := 0; i < 12; i++ {
		r := e.sendReq()
		r.IdempotencyKey = newID()
		if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); err != nil {
			t.Fatal(err)
		}
	}
	done := make(chan int, 4)
	for i := 0; i < 4; i++ {
		go func() { done <- e.sender().RunOnce(ctx) }()
	}
	total := 0
	for i := 0; i < 4; i++ {
		total += <-done
	}
	e.sender().RunOnce(ctx)
	if n := len(e.smtp.Messages()); n != 12 {
		t.Fatalf("%d messages delivered for 12 queued (claimed %d)", n, total)
	}
	seen := map[string]bool{}
	for _, m := range e.smtp.Messages() {
		id := messageIDOf(m.Data)
		if seen[id] {
			t.Fatalf("Message-ID %s delivered twice", id)
		}
		seen[id] = true
	}
}

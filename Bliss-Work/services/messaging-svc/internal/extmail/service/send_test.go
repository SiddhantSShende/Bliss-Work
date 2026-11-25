package service

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/smtpc"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func (e *env) sender() *Sender {
	return &Sender{Service: e.svc, WorkerID: "test", Concurrency: 4, MaxAttempts: 3}
}

func (e *env) sendReq() SendRequest {
	return SendRequest{AccountID: e.acct.ID, To: []smtpc.Address{{Name: "Bob", Address: "bob@example.org"}},
		Bcc: []smtpc.Address{{Address: "carol@example.net"}}, Subject: "Héllo", TextBody: "body text\n", IdempotencyKey: newID()}
}

func status(t *testing.T, e *env, id string) *store.ExtOutgoingStatus {
	t.Helper()
	s, err := e.st.GetExtOutgoingStatus(context.Background(), e.org, e.user, id)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestSendThroughTheMembersOwnSMTP(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.syncNow(t) // learns the folder list, which is how we know where "Sent" is
	ctx := context.Background()
	req := e.sendReq()
	id, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", req)
	if err != nil {
		t.Fatal(err)
	}
	// Queued durably, not yet sent: the request did not wait on SMTP.
	if st := status(t, e, id); st.Status != "queued" || len(e.smtp.Messages()) != 0 {
		t.Fatalf("%+v", st)
	}
	if n := e.sender().RunOnce(ctx); n != 1 {
		t.Fatalf("attempted %d", n)
	}
	got := e.smtp.Messages()
	if len(got) != 1 || got[0].From != e.imap.User || len(got[0].Rcpts) != 2 {
		t.Fatalf("%+v", got)
	}
	if strings.Contains(got[0].Data, "carol@example.net") {
		t.Fatal("Bcc recipient leaked into the headers")
	}
	if !strings.Contains(got[0].Data, "From: \"Alice\" <alice@example.com>") {
		t.Fatalf("From header: %s", got[0].Data)
	}
	st := status(t, e, id)
	if st.Status != "sent" || st.SentAt == nil {
		t.Fatalf("%+v", st)
	}
	// A generic IMAP/SMTP server does not file a Sent copy itself, so we APPEND one.
	if st, err := imapOpen(t, e).Select("Sent", false); err != nil || st.Exists != 1 {
		t.Fatalf("sent copy not filed: %+v %v", st, err)
	}
	// The message body is wiped from the queue once sent.
	if n := e.sender().RunOnce(ctx); n != 0 {
		t.Fatalf("sent message re-attempted (%d)", n)
	}
}

func TestSendIsIdempotent(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	req := e.sendReq()
	id1, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", req)
	if err != nil {
		t.Fatal(err)
	}
	id2, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", req) // a double-tap / client retry
	if err != nil || id1 != id2 {
		t.Fatalf("second submission queued separately: %s vs %s (%v)", id1, id2, err)
	}
	e.sender().RunOnce(ctx)
	if n := len(e.smtp.Messages()); n != 1 {
		t.Fatalf("delivered %d copies, want 1", n)
	}
}

func TestSendRetriesTransientFailuresAndGivesUpOnPermanentOnes(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())

	// A 4xx from the provider is DEFINITIVE ("not accepted") and temporary: retried with backoff.
	e.smtp.ReplyToData(451, "mailbox busy, try later")
	x := e.sender()
	x.RunOnce(ctx)
	st := status(t, e, id)
	if st.Status != "queued" || st.Attempts != 1 || st.Error != "temporary" {
		t.Fatalf("after first failure: %+v", st)
	}
	// Not due again until the backoff elapses.
	if n := x.RunOnce(ctx); n != 0 {
		t.Fatalf("retried immediately (%d)", n)
	}
	// Provider recovers; the backoff has elapsed.
	e.smtp.ReplyToData(0, "")
	makeOutgoingDue(t, e, id)
	x.RunOnce(ctx)
	if st := status(t, e, id); st.Status != "sent" || st.ProviderCode != 250 {
		t.Fatalf("after recovery: %+v", st)
	}
	if n := len(e.smtp.Messages()); n != 1 {
		t.Fatalf("%d copies", n)
	}

	// Wrong password: permanent, and the account is not hammered with retries.
	id2, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	_ = e.st.ReplaceExtAccountSecret(ctx, e.org, e.user, e.acct.ID, "changed-password")
	x.RunOnce(ctx)
	if st := status(t, e, id2); st.Status != "failed" || st.Error != "auth_failed" || st.Attempts != 1 {
		t.Fatalf("%+v", st)
	}
	if n := len(e.smtp.Messages()); n != 1 {
		t.Fatal("a message was sent with bad credentials")
	}

	// A 5xx is permanent and its code is recorded.
	_ = e.st.ReplaceExtAccountSecret(ctx, e.org, e.user, e.acct.ID, e.imap.Pass)
	e.smtp.ReplyToData(554, "rejected as spam")
	id3, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	x.RunOnce(ctx)
	if st := status(t, e, id3); st.Status != "failed" || st.Error != "rejected" {
		t.Fatalf("%+v", st)
	}
	atts, _ := e.st.ListExtSendAttempts(ctx, e.org, e.user, id3)
	if len(atts) != 1 || atts[0].Outcome != "rejected" || atts[0].Code != 554 || !atts[0].DataSent {
		t.Fatalf("attempts: %+v", atts)
	}

	// Exhausting the attempt budget fails the send rather than retrying forever.
	e.smtp.ReplyToData(451, "busy")
	id4, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	for i := 0; i < 4; i++ {
		makeOutgoingDue(t, e, id4)
		x.RunOnce(ctx)
	}
	if st := status(t, e, id4); st.Status != "failed" || st.Attempts != 3 {
		t.Fatalf("%+v", st)
	}
}

func TestBlockedDestinationIsAPermanentFailureNotARetry(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	e.svc.Policy.Ports = []int{1} // the SMTP port is no longer permitted
	e.sender().RunOnce(ctx)
	if st := status(t, e, id); st.Status != "failed" || st.Error != "blocked_host" {
		t.Fatalf("%+v", st)
	}
}

func makeOutgoingDue(t *testing.T, e *env, id string) {
	t.Helper()
	ctx := context.Background()
	tx, _ := e.st.Pool().Begin(ctx)
	defer tx.Rollback(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	if _, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET next_attempt_at = now() - interval '1 second', lease_until = NULL WHERE id = $1`, id); err != nil {
		t.Fatal(err)
	}
	_ = tx.Commit(ctx)
}

func TestSendValidationAndAuthorization(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	ctx := context.Background()
	for name, mut := range map[string]func(*SendRequest){
		"subject injection": func(r *SendRequest) { r.Subject = "hi\r\nBcc: evil@x.com" },
		"address injection": func(r *SendRequest) { r.To[0].Address = "bob@example.org\r\nRCPT TO:<evil@x.com>" },
		"name injection":    func(r *SendRequest) { r.To[0].Name = "Bob\nX-Evil: 1" },
		"no recipients":     func(r *SendRequest) { r.To, r.Bcc = nil, nil },
		"huge body":         func(r *SendRequest) { r.TextBody = strings.Repeat("x", 2<<20) },
	} {
		r := e.sendReq()
		mut(&r)
		if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrBadRequest) {
			t.Errorf("%s: want ErrBadRequest, got %v", name, err)
		}
	}
	// Someone else's account.
	if _, err := e.svc.QueueSend(ctx, e.org, newID(), "enterprise", e.sendReq()); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("send from a colleague's mailbox: %v", err)
	}
	// Plan gate applies to sending too.
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "free", e.sendReq()); !errors.Is(err, ErrNotEntitled) {
		t.Fatalf("free plan send via IMAP account: %v", err)
	}
	// Status is private to the sender.
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	if _, err := e.st.GetExtOutgoingStatus(ctx, e.org, newID(), id); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("status leaked to another member: %v", err)
	}
	if len(e.smtp.Messages()) != 0 {
		t.Fatal("rejected sends reached SMTP")
	}
}

func TestReplyThreadingComesFromTheStoredOriginal(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", msg("orig123", "Question", "can you?"))
	e.syncNow(t)
	orig := e.only(t, "Question")
	ctx := context.Background()
	r := e.sendReq()
	r.Subject, r.ReplyToMessageID = "Re: Question", orig.ID
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); err != nil {
		t.Fatal(err)
	}
	e.sender().RunOnce(ctx)
	data := e.smtp.Messages()[0].Data
	if !strings.Contains(data, "In-Reply-To: <orig123@example.org>") || !strings.Contains(data, "References: <orig123@example.org>") {
		t.Fatalf("threading headers missing:\n%s", data)
	}
	// Replying to someone else's message is refused.
	r.ReplyToMessageID = orig.ID
	if _, err := e.svc.QueueSend(ctx, e.org, newID(), "enterprise", r); err == nil {
		t.Fatal("replied via another member's mailbox")
	}
	_ = time.Second
}

func TestSendQuotaStopsBulkMailing(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.svc.Cfg.SendPending = 3
	ctx := context.Background()
	for i := 0; i < 3; i++ {
		r := e.sendReq()
		r.IdempotencyKey = newID()
		if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); err != nil {
			t.Fatalf("send %d: %v", i, err)
		}
	}
	r := e.sendReq()
	r.IdempotencyKey = newID()
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrSendLimit) {
		t.Fatalf("queue depth not bounded: %v", err)
	}
	e.svc.Cfg.SendPending = 50
	e.svc.Cfg.SendPerDay = 3
	if _, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrSendLimit) {
		t.Fatalf("daily quota not enforced: %v", err)
	}
	// Another member is unaffected.
	if n, _, _ := e.st.ExtOutgoingLoad(ctx, e.org, newID(), time.Now().Add(-time.Hour)); n != 0 {
		t.Fatalf("quota leaked across members: %d", n)
	}
}

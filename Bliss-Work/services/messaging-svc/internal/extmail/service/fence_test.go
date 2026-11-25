package service

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func claimOne(t *testing.T, e *env, id string) store.ExtOutgoingWork {
	t.Helper()
	w, err := e.st.ClaimExtOutgoing(context.Background(), 10, time.Minute)
	if err != nil {
		t.Fatal(err)
	}
	for _, x := range w {
		if x.ID == id {
			return x
		}
	}
	t.Fatalf("send %s was not claimed", id)
	return store.ExtOutgoingWork{}
}

// finalizeOutgoing settles every send this test left behind. ClaimExtOutgoing is global
// (it works for every org in the database), so a row left 'queued' here would be claimed
// by a later test's sender and break its counts.
func finalizeOutgoing(t *testing.T, e *env) {
	t.Helper()
	t.Cleanup(func() {
		_ = e.st.WithBypassForTest(context.Background(), func(exec func(string, ...any) error) error {
			return exec(`UPDATE ext_mail_outgoing SET status = 'failed', lease_until = NULL
				WHERE org_id = $1 AND status NOT IN ('sent', 'failed', 'discarded')`, e.org)
		})
	})
}

func expireLease(t *testing.T, e *env, id string) {
	t.Helper()
	if err := e.st.WithBypassForTest(context.Background(), func(exec func(string, ...any) error) error {
		return exec(`UPDATE ext_mail_outgoing SET lease_until = now() - interval '1 second' WHERE id = $1`, id)
	}); err != nil {
		t.Fatal(err)
	}
}

// A worker that stalled past its lease must not be able to start DATA for a message
// another worker has since re-claimed: that would deliver it twice.
func TestStaleWorkerCannotStartDataAfterAnotherWorkerReclaimed(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	finalizeOutgoing(t, e)
	ctx := context.Background()
	id, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	if err != nil {
		t.Fatal(err)
	}
	a := claimOne(t, e, id)
	expireLease(t, e, id) // worker A stalls past its lease before DATA
	b := claimOne(t, e, id)
	if b.Attempts == a.Attempts {
		t.Fatalf("a re-claim must be distinguishable from the first claim: both attempt %d", a.Attempts)
	}
	if err := e.st.MarkExtDataStarted(ctx, e.org, id, a.Attempts); !errors.Is(err, store.ErrExtLeaseLost) {
		t.Fatalf("the stale worker was allowed to start DATA: %v", err)
	}
	if err := e.st.MarkExtDataStarted(ctx, e.org, id, b.Attempts); err != nil {
		t.Fatalf("the current owner was refused: %v", err)
	}
}

// A delivered / failed / discarded message is final. A late settle, hold or retry
// from a stale worker must not put it back in the queue (and must not wipe or re-send it).
func TestSettledSendsAreNotOverwrittenByLateWriters(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	finalizeOutgoing(t, e)
	ctx := context.Background()
	for _, final := range []string{"sent", "failed"} {
		id, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
		if err != nil {
			t.Fatal(err)
		}
		w := claimOne(t, e, id)
		if err := e.st.FinishExtOutgoing(ctx, e.org, id, store.ExtOutgoingResult{Status: final}); err != nil {
			t.Fatal(err)
		}
		_ = e.st.FinishExtOutgoing(ctx, e.org, id, store.ExtOutgoingResult{Status: "queued", ErrCode: "late", Retry: time.Second})
		_ = e.st.HoldExtOutgoing(ctx, e.org, id, time.Minute)
		if got := status(t, e, id).Status; got != final {
			t.Fatalf("%s send was overwritten by a late writer: now %q", final, got)
		}
		if got, err := e.st.SettleExtSendPanic(ctx, e.org, id, time.Second); err != nil || got != "" {
			t.Fatalf("a panic after settling changed a %s send: %q %v", final, got, err)
		}
		_ = w
	}
	// A member's discard decision survives a reconciliation that lands afterwards.
	id, _ := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	claimOne(t, e, id)
	if err := e.st.FinishExtOutgoing(ctx, e.org, id, store.ExtOutgoingResult{Status: "ambiguous", ErrCode: "outcome_unknown"}); err != nil {
		t.Fatal(err)
	}
	if err := e.svc.ResolveSend(ctx, e.org, e.user, id, "discard"); err != nil {
		t.Fatal(err)
	}
	_ = e.st.FinishExtOutgoing(ctx, e.org, id, store.ExtOutgoingResult{Status: "sent", Resolution: "found_in_sent"})
	if got := status(t, e, id).Status; got != "discarded" {
		t.Fatalf("a late reconciliation overwrote the member's discard: %q", got)
	}
}

// A worker that panics mid-send: before DATA the server never had the message
// (retry is safe); after DATA it may have it (must be ambiguous, never re-sent).
func TestPanicDuringSendIsSettledBySafety(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	finalizeOutgoing(t, e)
	ctx := context.Background()
	for _, tc := range []struct {
		dataStarted bool
		want        string
	}{{false, "queued"}, {true, "ambiguous"}} {
		id, err := e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
		if err != nil {
			t.Fatal(err)
		}
		w := claimOne(t, e, id)
		if tc.dataStarted {
			if err := e.st.MarkExtDataStarted(ctx, e.org, id, w.Attempts); err != nil {
				t.Fatal(err)
			}
		}
		got, err := e.st.SettleExtSendPanic(ctx, e.org, id, time.Second)
		if err != nil || got != tc.want {
			t.Fatalf("dataStarted=%v: want %q, got %q (%v)", tc.dataStarted, tc.want, got, err)
		}
		if st := status(t, e, id).Status; st != tc.want {
			t.Fatalf("dataStarted=%v: stored status %q, want %q", tc.dataStarted, st, tc.want)
		}
	}
	// An ambiguous-after-panic message is not picked up for delivery again.
	e.sender().RunOnce(ctx)
	if n := len(e.smtp.Messages()); n != 0 {
		t.Fatalf("%d copies delivered: the post-DATA panic row was re-sent", n)
	}
}

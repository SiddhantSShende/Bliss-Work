package service

import (
	"context"
	"net/url"
	"testing"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

// startAndAuthorise plays the browser: Start, then the provider redirects back
// with (state, code). Returns what the callback would receive.
func (e *env) startAndAuthorise(t *testing.T, provider, plan, accountID string) (state, code, cookie string) {
	t.Helper()
	u, sess, err := e.svc.StartOAuth(context.Background(), e.org, e.user, plan, provider, accountID, "/app/mail")
	if err != nil {
		t.Fatalf("start: %v", err)
	}
	q, _ := url.Parse(u)
	state = q.Query().Get("state")
	e.idp.mu.Lock()
	e.idp.codes["code-"+state[:8]] = q.Query().Get("code_challenge")
	e.idp.mu.Unlock()
	return state, "code-" + state[:8], sess
}

func TestOAuthConnectEndToEndThenSyncOverXOAUTH2(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	ctx := context.Background()
	state, code, cookie := e.startAndAuthorise(t, oauth.Microsoft, "free", "")
	res := e.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie)
	if res.Outcome != "connected" || res.Redirect != "/app/mail" || res.AccountID == "" {
		t.Fatalf("%+v", res)
	}
	a, err := e.st.GetExtAccount(ctx, e.org, e.user, res.AccountID)
	if err != nil || a.Provider != "microsoft" || a.AuthKind != "oauth" || a.Email != e.imap.User {
		t.Fatalf("%+v %v", a, err)
	}
	e.acct = a
	// The refresh token — and only that — is stored, encrypted.
	w, _ := e.st.ExtAccountCreds(ctx, e.org, e.user, a.ID)
	if w.Secret != "rt-1" {
		t.Fatalf("stored secret %q", w.Secret)
	}

	// A real sync over IMAP AUTHENTICATE XOAUTH2 with a token obtained by refresh.
	e.imap.Deliver(t, "INBOX", msg("1", "Over oauth", "hello"))
	e.syncNow(t)
	if got := e.only(t, "Over oauth"); got.AccountID != a.ID {
		t.Fatalf("%+v", got)
	}
	// And a send over SMTP XOAUTH2.
	id, err := e.svc.QueueSend(ctx, e.org, e.user, "free", e.sendReq())
	if err != nil {
		t.Fatal(err)
	}
	e.sender().RunOnce(ctx)
	if st := status(t, e, id); st.Status != "sent" || e.smtp.LastMech() != "XOAUTH2" || e.smtp.LastBearer() != "good-token" {
		t.Fatalf("%+v mech=%s", st, e.smtp.LastMech())
	}
}

func TestOAuthCallbackSecurity(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	ctx := context.Background()

	// Replay: a state is single-use.
	state, code, cookie := e.startAndAuthorise(t, oauth.Microsoft, "free", "")
	if r := e.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie); r.Outcome != "connected" {
		t.Fatalf("%+v", r)
	}
	if r := e.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie); r.Outcome != "invalid_state" {
		t.Fatalf("replayed callback: %+v", r)
	}

	// A stolen state without the starting browser's cookie fails — and burns the state.
	e2 := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	state, code, cookie = e2.startAndAuthorise(t, oauth.Microsoft, "free", "")
	for _, bad := range []string{"", "forged", cookie + "x"} {
		e2.idp.mu.Lock()
		e2.idp.codes[code] = "" // keep the code unusable regardless; we are testing the cookie gate
		e2.idp.mu.Unlock()
		state, code, cookie = e2.startAndAuthorise(t, oauth.Microsoft, "free", "")
		if r := e2.svc.FinishOAuth(context.Background(), oauth.Microsoft, state, code, "", bad); r.Outcome != "invalid_state" {
			t.Errorf("cookie %q accepted: %+v", bad, r)
		}
		if r := e2.svc.FinishOAuth(context.Background(), oauth.Microsoft, state, code, "", cookie); r.Outcome != "invalid_state" {
			t.Errorf("state survived a failed attempt: %+v", r)
		}
	}
	if l, _ := e2.st.ListExtAccounts(ctx, e2.org, e2.user); len(l) != 0 {
		t.Fatal("an account was created by a callback that failed validation")
	}

	// State from one provider cannot complete another's callback.
	e3 := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	state, code, cookie = e3.startAndAuthorise(t, oauth.Microsoft, "free", "")
	if r := e3.svc.FinishOAuth(ctx, oauth.Gmail, state, code, "", cookie); r.Outcome != "invalid_state" {
		t.Fatalf("cross-provider callback: %+v", r)
	}
	// User declined / provider error.
	state, _, cookie = e3.startAndAuthorise(t, oauth.Microsoft, "free", "")
	if r := e3.svc.FinishOAuth(ctx, oauth.Microsoft, state, "", "access_denied", cookie); r.Outcome != "access_denied" || r.Redirect != "/app/mail" {
		t.Fatalf("%+v", r)
	}
	// Unknown state.
	if r := e3.svc.FinishOAuth(ctx, oauth.Microsoft, "does-not-exist", "x", "", "y"); r.Outcome != "invalid_state" || r.Redirect != "" {
		t.Fatalf("%+v", r)
	}
	// A grant the mailbox does not accept (IMAP disabled / admin consent missing) is not stored.
	e3.imap.SetBearerToken("a-different-token")
	state, code, cookie = e3.startAndAuthorise(t, oauth.Microsoft, "free", "")
	if r := e3.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie); r.Outcome != "imap_denied" {
		t.Fatalf("%+v", r)
	}
	if l, _ := e3.st.ListExtAccounts(ctx, e3.org, e3.user); len(l) != 0 {
		t.Fatal("an unusable grant was stored")
	}
}

func TestRedirectAfterCannotBeAnOpenRedirect(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	for in, want := range map[string]string{
		"/app/mail": "/app/mail", "": "", "https://evil.example/x": "", "//evil.example": "", "/\\evil.example": "",
		"javascript:alert(1)": "", "/ok\r\nSet-Cookie: x=1": "", "http:evil": "", "/\t/evil.example": "", "/\x0b/evil": "", "/a\x7f": "",
	} {
		if got := e.svc.safeRedirect(in); got != want {
			t.Errorf("safeRedirect(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestReauthorisationMustBeForTheSameMailbox(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	ctx := context.Background()
	state, code, cookie := e.startAndAuthorise(t, oauth.Microsoft, "free", "")
	res := e.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie)
	if res.Outcome != "connected" {
		t.Fatal(res)
	}
	// Mark it needing re-auth, then re-authorise as the SAME mailbox.
	exttestFail(t, e, res.AccountID)
	state, code, cookie = e.startAndAuthorise(t, oauth.Microsoft, "free", res.AccountID)
	if r := e.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie); r.Outcome != "connected" || r.AccountID != res.AccountID {
		t.Fatalf("%+v", r)
	}
	if a, _ := e.st.GetExtAccount(ctx, e.org, e.user, res.AccountID); a.Status != "active" {
		t.Fatalf("%+v", a)
	}
	// The identity provider now says the user signed in as someone else.
	e.idp.mu.Lock()
	e.idp.email = "mallory@example.com"
	e.idp.mu.Unlock()
	state, code, cookie = e.startAndAuthorise(t, oauth.Microsoft, "free", res.AccountID)
	if r := e.svc.FinishOAuth(ctx, oauth.Microsoft, state, code, "", cookie); r.Outcome != "wrong_account" {
		t.Fatalf("re-auth with a different mailbox: %+v", r)
	}
	// Re-authorising someone else's account is impossible at Start.
	if _, _, err := e.svc.StartOAuth(ctx, e.org, newID(), "free", oauth.Microsoft, res.AccountID, ""); err == nil {
		t.Fatal("started re-auth for an account the caller does not own")
	}
	_ = store.ErrNotFound
}

func exttestFail(t *testing.T, e *env, id string) {
	t.Helper()
	ctx := context.Background()
	tx, _ := e.st.Pool().Begin(ctx)
	defer tx.Rollback(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	_, _ = tx.Exec(ctx, `UPDATE ext_mail_accounts SET status='needs_reauth', status_detail='auth_failed' WHERE id=$1`, id)
	_ = tx.Commit(ctx)
}

package service

// Integration tests for the service layer. Real IMAP and SMTP servers over real
// TLS, real Postgres with RLS enforced, a real clamd when CLAMAV_TEST_ADDR is set,
// and a local fake OAuth identity provider (the ONLY thing that is not the real
// system — no provider credentials exist in this environment).

import (
	"context"
	"encoding/base64"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/extmail/exttest"
	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/scan"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/extmail/syncer"
	"github.com/task-board/messaging-svc/internal/store"
)

type env struct {
	st    *store.Store
	imap  *imaptest.Server
	smtp  *smtptest.Server
	svc   *Service
	idp   *fakeIdP
	org   string
	user  string
	acct  *store.ExtAccount
	tlsOK bool
}

func newID() string { return uuid.NewString() }

// fakeIdP issues tokens the test IMAP/SMTP servers accept.
type fakeIdP struct {
	srv   *httptest.Server
	mu    sync.Mutex
	codes map[string]string // code → PKCE challenge
	email string
}

func (f *fakeIdP) handle(w http.ResponseWriter, r *http.Request) {
	_ = r.ParseForm()
	f.mu.Lock()
	defer f.mu.Unlock()
	w.Header().Set("Content-Type", "application/json")
	switch r.PostForm.Get("grant_type") {
	case "authorization_code":
		code := r.PostForm.Get("code")
		ch, ok := f.codes[code]
		delete(f.codes, code)
		if !ok || ch != oauthChallenge(r.PostForm.Get("code_verifier")) {
			w.WriteHeader(400)
			_, _ = w.Write([]byte(`{"error":"invalid_grant"}`))
			return
		}
		idt := "h." + base64.RawURLEncoding.EncodeToString([]byte(`{"email":"`+f.email+`","name":"Alice"}`)) + ".s"
		_, _ = w.Write([]byte(`{"access_token":"good-token","refresh_token":"rt-1","expires_in":3600,"id_token":"` + idt + `"}`))
	case "refresh_token":
		_, _ = w.Write([]byte(`{"access_token":"good-token","refresh_token":"rt-1","expires_in":3600}`))
	}
}

func setup(t *testing.T, imapMode imaptest.Mode, smtpMode smtptest.Mode) *env {
	t.Helper()
	st := exttest.OpenStore(t)
	exttest.ParkOtherAccounts(t, st)
	im := imaptest.Start(t, imapMode)
	sm := smtptest.Start(t, smtpMode)
	im.SetBearerToken("good-token")

	idp := &fakeIdP{codes: map[string]string{}, email: im.User}
	idp.srv = httptest.NewServer(http.HandlerFunc(idp.handle))
	t.Cleanup(idp.srv.Close)

	oc := &oauth.Client{
		Apps: map[string]oauth.App{
			oauth.Gmail:     {ClientID: "id", ClientSecret: "secret"},
			oauth.Microsoft: {ClientID: "id", ClientSecret: "secret"},
		},
		Override: map[string]oauth.Endpoints{
			oauth.Gmail:     {Authorize: "https://accounts.example/auth", Token: idp.srv.URL, Revoke: idp.srv.URL + "/revoke"},
			oauth.Microsoft: {Authorize: "https://login.example/auth", Token: idp.srv.URL},
		},
	}
	var scanner scan.Scanner = scan.None{}
	if addr := os.Getenv("CLAMAV_TEST_ADDR"); addr != "" {
		scanner = &scan.ClamAV{Addr: addr, Timeout: 30 * time.Second, MaxBytes: 25 << 20}
	}
	pol := netguard.Policy{AllowPrivate: true, Ports: []int{im.Port, sm.Port}}
	preset := Preset{"localhost", "localhost", im.Port, sm.Port, "tls", "tls", "archive", false}
	if imapMode == imaptest.StartTLS {
		preset.IMAPSecurity = "starttls"
	}
	if smtpMode == smtptest.StartTLS {
		preset.SMTPSecurity = "starttls"
	}
	svc := &Service{
		Store: st, OAuth: oc, Tokens: &oauth.Source{Store: st, Client: oc}, Scanner: scanner, Policy: pol,
		Cfg: Config{RedirectBase: "https://app.example/ext-mail/oauth/callback", AttachmentMax: 25 << 20},
		Log: slog.New(slog.NewTextHandler(io.Discard, nil)), TLSRoots: im.Roots,
		PresetOverride: map[string]Preset{oauth.Gmail: preset, oauth.Microsoft: preset},
	}
	e := &env{st: st, imap: im, smtp: sm, svc: svc, idp: idp, org: newID(), user: newID()}
	if err := st.UpsertExtOrgState(context.Background(), store.ExtOrgState{OrgID: e.org, Plan: "enterprise", Source: "auth-svc"}); err != nil {
		t.Fatal(err)
	}
	return e
}

func (e *env) connect(t *testing.T) {
	t.Helper()
	a, err := e.svc.ConnectIMAP(context.Background(), e.org, e.user, "enterprise", ConnectIMAPRequest{
		Email: e.imap.User, DisplayName: "Alice", Username: e.imap.User, Password: e.imap.Pass,
		IMAPHost: e.imap.Host, IMAPPort: e.imap.Port, IMAPSecurity: "tls",
		SMTPHost: e.smtp.Host, SMTPPort: e.smtp.Port, SMTPSecurity: "tls"})
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	e.acct = a
}

func (e *env) syncNow(t *testing.T) {
	t.Helper()
	ctx := context.Background()
	exttest.MakeDue(t, e.st, e.acct.ID)
	w := syncer.New(e.st, e.svc.Tokens, syncer.Config{
		Policy: e.svc.Policy, TLSRoots: e.imap.Roots, Logger: slog.New(slog.NewTextHandler(io.Discard, nil))})
	if n := w.RunOnce(ctx); n != 1 {
		t.Fatalf("synced %d accounts", n)
	}
}

func (e *env) list(t *testing.T, f store.ExtListFilter) []store.ExtMessageSummary {
	t.Helper()
	l, _, err := e.st.ListExtMessages(context.Background(), e.org, e.user, f, nil, 100)
	if err != nil {
		t.Fatal(err)
	}
	return l
}

func (e *env) only(t *testing.T, subject string) store.ExtMessageSummary {
	t.Helper()
	for _, m := range e.list(t, store.ExtListFilter{}) {
		if m.Subject == subject {
			return m
		}
	}
	t.Fatalf("message %q not found", subject)
	return store.ExtMessageSummary{}
}

func msg(id, subject, body string) string {
	return "From: Bob <bob@example.org>\nTo: alice@example.com\nSubject: " + subject + "\nMessage-ID: <" + id + "@example.org>\nDate: Mon, 02 Jan 2026 15:04:05 +0000\nContent-Type: text/plain\n\n" + body + "\n"
}

func withPart(subject, boundary, ctype, filename, b64 string) string {
	return "From: Carol <carol@example.org>\nTo: alice@example.com\nSubject: " + subject + "\nMessage-ID: <" + newID()[:8] + "@example.org>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"" + boundary + "\"\n\n--" + boundary + "\nContent-Type: text/plain\n\nsee attached\n--" + boundary + "\nContent-Type: " + ctype + "; name=\"" + filename + "\"\nContent-Disposition: attachment; filename=\"" + filename + "\"\nContent-Transfer-Encoding: base64\n\n" + b64 + "\n--" + boundary + "--\n"
}

func b64(b []byte) string { return base64.StdEncoding.EncodeToString(b) }

var _ = strings.TrimSpace

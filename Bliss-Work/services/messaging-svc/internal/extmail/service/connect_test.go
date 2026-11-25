package service

import (
	"context"
	"errors"
	"net/netip"
	"strings"
	"testing"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/smtptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func (e *env) req() ConnectIMAPRequest {
	return ConnectIMAPRequest{Email: e.imap.User, Username: e.imap.User, Password: e.imap.Pass,
		IMAPHost: e.imap.Host, IMAPPort: e.imap.Port, IMAPSecurity: "tls",
		SMTPHost: e.smtp.Host, SMTPPort: e.smtp.Port, SMTPSecurity: "tls"}
}

func TestPlanGating(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	for _, c := range []struct {
		provider, plan string
		want           bool
	}{
		{"microsoft", "free", true}, {"microsoft", "", true}, {"microsoft", "enterprise", true},
		{"gmail", "free", false}, {"gmail", "", false}, {"gmail", "enterprise", true}, {"gmail", "ENTERPRISE", true},
		{"imap", "free", false}, {"imap", "enterprise", true}, {"imap", "pro", false},
	} {
		if got := e.svc.Entitled(c.provider, c.plan); got != c.want {
			t.Errorf("Entitled(%s, %q) = %v, want %v", c.provider, c.plan, got, c.want)
		}
	}
	ctx := context.Background()
	// Enforced at the entry points, not just in the predicate.
	if _, err := e.svc.ConnectIMAP(ctx, e.org, e.user, "free", e.req()); !errors.Is(err, ErrNotEntitled) {
		t.Fatalf("free plan IMAP connect: %v", err)
	}
	if n, _ := e.st.ListExtAccounts(ctx, e.org, e.user); len(n) != 0 {
		t.Fatal("an account was created despite the plan gate")
	}
	if _, _, err := e.svc.StartOAuth(ctx, e.org, e.user, "free", oauth.Gmail, "", ""); !errors.Is(err, ErrNotEntitled) {
		t.Fatalf("free plan Gmail start: %v", err)
	}
	if _, _, err := e.svc.StartOAuth(ctx, e.org, e.user, "free", oauth.Microsoft, "", ""); err != nil {
		t.Fatalf("free plan Outlook start must work: %v", err)
	}
}

func TestConnectIMAPProvesTheCredentialsBeforeStoringThem(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	ctx := context.Background()
	bad := e.req()
	bad.Password = "wrong"
	if _, err := e.svc.ConnectIMAP(ctx, e.org, e.user, "enterprise", bad); !errors.Is(err, ErrAuthFailed) {
		t.Fatalf("wrong IMAP password: %v", err)
	}
	// IMAP ok but SMTP host rejects: still not stored.
	if n, _ := e.st.ListExtAccounts(ctx, e.org, e.user); len(n) != 0 {
		t.Fatal("a mailbox with bad credentials was stored")
	}
	e.connect(t)
	if e.acct.Status != "active" || e.acct.Provider != "imap" || e.acct.AuthKind != "password" {
		t.Fatalf("%+v", e.acct)
	}
	if _, err := e.svc.ConnectIMAP(ctx, e.org, e.user, "enterprise", e.req()); !errors.Is(err, store.ErrExtAccountExists) {
		t.Fatalf("second connect of the same mailbox: %v", err)
	}
}

func TestConnectRefusesInsecureAndForbiddenServers(t *testing.T) {
	e := setup(t, imaptest.PlainOnly, smtptest.ImplicitTLS)
	ctx := context.Background()
	r := e.req()
	r.IMAPSecurity = "starttls"
	if _, err := e.svc.ConnectIMAP(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrInsecure) {
		t.Fatalf("server without TLS: %v", err)
	}
	for _, sec := range []string{"", "none", "plain", "ssl"} {
		r := e.req()
		r.IMAPSecurity = sec
		if _, err := e.svc.ConnectIMAP(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrBadRequest) {
			t.Errorf("security %q accepted: %v", sec, err)
		}
	}
	// SSRF: tenant-supplied hosts/ports under the PRODUCTION policy.
	prod := *e.svc
	prod.Policy = netguard.Policy{}
	for _, c := range []struct {
		host string
		port int
	}{{"169.254.169.254", 993}, {"127.0.0.1", 993}, {"10.0.0.5", 143}, {"localhost", 5432}, {"mail.example.com", 6379}, {"mail.example.com", 9092}, {"evil.com/x", 993}} {
		r := e.req()
		r.IMAPHost, r.IMAPPort = c.host, c.port
		if _, err := prod.ConnectIMAP(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrBlockedHost) {
			t.Errorf("%s:%d: want ErrBlockedHost, got %v", c.host, c.port, err)
		}
		r = e.req()
		r.SMTPHost, r.SMTPPort = c.host, c.port
		if _, err := prod.ConnectIMAP(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrBlockedHost) {
			t.Errorf("smtp %s:%d: want ErrBlockedHost, got %v", c.host, c.port, err)
		}
	}
	for _, mut := range []func(*ConnectIMAPRequest){
		func(r *ConnectIMAPRequest) { r.Email = "not-an-email" },
		func(r *ConnectIMAPRequest) { r.Email = "a@b.com\r\nBcc: x@y.com" },
		func(r *ConnectIMAPRequest) { r.Username = "" },
		func(r *ConnectIMAPRequest) { r.Password = "p\r\nA1 LOGOUT" },
		func(r *ConnectIMAPRequest) { r.Username = strings.Repeat("u", 400) },
	} {
		r := e.req()
		mut(&r)
		if _, err := e.svc.ConnectIMAP(ctx, e.org, e.user, "enterprise", r); !errors.Is(err, ErrBadRequest) {
			t.Errorf("bad input accepted: %v", err)
		}
	}
}

func TestDisconnectRemovesEverythingButTouchesNoProviderMail(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	e.connect(t)
	e.imap.Deliver(t, "INBOX", msg("1", "Keep me on the server", "x"))
	e.syncNow(t)
	if len(e.list(t, store.ExtListFilter{})) != 1 {
		t.Fatal("setup")
	}
	if err := e.svc.Disconnect(context.Background(), e.org, newID(), e.acct.ID); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("colleague disconnect: %v", err)
	}
	if err := e.svc.Disconnect(context.Background(), e.org, e.user, e.acct.ID); err != nil {
		t.Fatal(err)
	}
	if n := len(e.list(t, store.ExtListFilter{})); n != 0 {
		t.Fatalf("%d local messages survive disconnect", n)
	}
	// Still on the provider.
	if st, err := imapOpen(t, e).Select("INBOX", false); err != nil || st.Exists != 1 {
		t.Fatalf("provider mail was affected by disconnect: %+v %v", st, err)
	}
}

func TestAuditTrailRecordsSecurityRelevantActionsWithoutContent(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	ctx := context.Background()
	_, _ = e.svc.ConnectIMAP(ctx, e.org, e.user, "free", e.req()) // denied by plan
	e.connect(t)
	_, _ = e.svc.QueueSend(ctx, e.org, e.user, "enterprise", e.sendReq())
	_ = e.svc.Disconnect(ctx, e.org, e.user, e.acct.ID)

	rows, err := e.st.ListExtAudit(ctx, e.org, 50)
	if err != nil {
		t.Fatal(err)
	}
	got := map[string]bool{}
	for _, r := range rows {
		got[r.Action] = true
		if r.UserID != e.user {
			t.Errorf("audit row attributed to %q", r.UserID)
		}
		// Machine codes only: no address, subject, host or credential may appear.
		for _, field := range []string{r.Detail, r.Action} {
			if strings.ContainsAny(field, "@ ") || strings.Contains(field, e.imap.Pass) {
				t.Errorf("audit row carries content: %+v", r)
			}
		}
	}
	for _, want := range []string{"entitlement.denied", "account.connected", "send.queued", "account.disconnected"} {
		if !got[want] {
			t.Errorf("missing audit action %q (have %v)", want, got)
		}
	}
	// Another org sees none of it.
	if other, _ := e.st.ListExtAudit(ctx, newID(), 50); len(other) != 0 {
		t.Fatal("audit rows leaked across orgs")
	}
}

func TestNameResolvingToAPrivateAddressDoesNotRevealInternalNames(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, smtptest.ImplicitTLS)
	prod := *e.svc
	prod.Policy = netguard.Policy{Resolver: privResolver{}}
	r := e.req()
	r.IMAPHost, r.IMAPPort = "postgres.internal.example", 993
	r.SMTPHost, r.SMTPPort = "smtp.example.com", 465 // valid under the production port policy
	if _, err := prod.ConnectIMAP(context.Background(), e.org, e.user, "enterprise", r); !errors.Is(err, ErrUnreachable) {
		t.Fatalf("a name that resolves to a private address must look like any unreachable host, got %v", err)
	}
}

type privResolver struct{}

func (privResolver) LookupNetIP(_ context.Context, _, _ string) ([]netip.Addr, error) {
	return []netip.Addr{netip.MustParseAddr("10.1.2.3")}, nil
}

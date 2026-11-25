package oauth

import (
	"context"
	"encoding/base64"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/extmail/exttest"
	"github.com/task-board/messaging-svc/internal/store"
)

// fakeIdP is a local token endpoint. It enforces what the real ones enforce:
// PKCE, single-use authorization codes, and refresh-token ROTATION.
type fakeIdP struct {
	srv       *httptest.Server
	mu        sync.Mutex
	codes     map[string]string // code → challenge
	refreshes map[string]bool   // valid refresh tokens
	issued    int
	refreshN  atomic.Int32
	failNext  string // "invalid_grant" | "500"
}

func newIdP(t *testing.T) *fakeIdP {
	f := &fakeIdP{codes: map[string]string{}, refreshes: map[string]bool{"rt-0": true}}
	f.srv = httptest.NewServer(http.HandlerFunc(f.handle))
	t.Cleanup(f.srv.Close)
	return f
}

func (f *fakeIdP) handle(w http.ResponseWriter, r *http.Request) {
	_ = r.ParseForm()
	f.mu.Lock()
	defer f.mu.Unlock()
	w.Header().Set("Content-Type", "application/json")
	if r.PostForm.Get("client_id") != "app-id" || r.PostForm.Get("client_secret") != "app-secret" {
		w.WriteHeader(401)
		_, _ = w.Write([]byte(`{"error":"invalid_client"}`))
		return
	}
	switch f.failNext {
	case "invalid_grant":
		f.failNext = ""
		w.WriteHeader(400)
		_, _ = w.Write([]byte(`{"error":"invalid_grant"}`))
		return
	case "500":
		f.failNext = ""
		w.WriteHeader(500)
		_, _ = w.Write([]byte(`{"error":"server_error <script>"}`))
		return
	}
	switch r.PostForm.Get("grant_type") {
	case "authorization_code":
		code := r.PostForm.Get("code")
		challenge, ok := f.codes[code]
		delete(f.codes, code) // single use
		ver := r.PostForm.Get("code_verifier")
		if !ok || challenge == "" || challenge != challengeOf(ver) {
			w.WriteHeader(400)
			_, _ = w.Write([]byte(`{"error":"invalid_grant"}`))
			return
		}
		f.issued++
		f.refreshes["rt-1"] = true
		idt := "x." + base64.RawURLEncoding.EncodeToString([]byte(`{"email":"Dana@Example.com","name":"Dana"}`)) + ".y"
		_, _ = w.Write([]byte(`{"access_token":"at-code","refresh_token":"rt-1","expires_in":3600,"id_token":"` + idt + `"}`))
	case "refresh_token":
		f.refreshN.Add(1)
		rt := r.PostForm.Get("refresh_token")
		if !f.refreshes[rt] {
			w.WriteHeader(400)
			_, _ = w.Write([]byte(`{"error":"invalid_grant"}`))
			return
		}
		delete(f.refreshes, rt) // rotation: the old one dies on use
		time.Sleep(80 * time.Millisecond)
		f.issued++
		next := "rt-" + string(rune('a'+f.issued))
		f.refreshes[next] = true
		_, _ = w.Write([]byte(`{"access_token":"at-` + next + `","refresh_token":"` + next + `","expires_in":3600}`))
	}
}

func challengeOf(v string) string { _, c := pkceFor(v); return c }

func pkceFor(v string) (string, string) {
	// same transform as NewPKCE
	return v, func() string {
		h := sha256sum(v)
		return base64.RawURLEncoding.EncodeToString(h)
	}()
}

func (f *fakeIdP) client() *Client {
	return &Client{
		Apps:     map[string]App{Gmail: {ClientID: "app-id", ClientSecret: "app-secret"}, Microsoft: {ClientID: "app-id", ClientSecret: "app-secret", Tenant: "organizations"}},
		Override: map[string]Endpoints{Gmail: {Token: f.srv.URL + "/token", Revoke: f.srv.URL + "/revoke"}, Microsoft: {Token: f.srv.URL + "/token"}},
	}
}

func TestAuthorizeURLCarriesPKCEStateAndLeastScopes(t *testing.T) {
	c := &Client{Apps: map[string]App{Gmail: {ClientID: "app-id", ClientSecret: "app-secret"}, Microsoft: {ClientID: "app-id", ClientSecret: "app-secret", Tenant: "contoso.onmicrosoft.com"}}}
	v, ch := NewPKCE()
	state, _ := NewState()
	for _, p := range []string{Gmail, Microsoft} {
		u, err := c.AuthorizeURL(p, state, ch, "https://app.example/cb", "me@example.com")
		if err != nil {
			t.Fatal(err)
		}
		q, _ := url.Parse(u)
		qs := q.Query()
		if qs.Get("code_challenge") != ch || qs.Get("code_challenge_method") != "S256" || qs.Get("state") != state ||
			qs.Get("response_type") != "code" || qs.Get("redirect_uri") != "https://app.example/cb" || qs.Get("login_hint") != "me@example.com" {
			t.Fatalf("%s: %v", p, qs)
		}
		if strings.Contains(u, v) {
			t.Fatal("PKCE verifier leaked into the authorize URL")
		}
		sc := qs.Get("scope")
		if p == Gmail && (!strings.Contains(sc, "https://mail.google.com/") || strings.Contains(sc, "contacts") || qs.Get("access_type") != "offline") {
			t.Fatalf("gmail scope/params: %s %v", sc, qs)
		}
		if p == Microsoft && (!strings.Contains(sc, "IMAP.AccessAsUser.All") || !strings.Contains(sc, "offline_access") || strings.Contains(sc, "Mail.ReadWrite")) {
			t.Fatalf("microsoft scope: %s", sc)
		}
	}
	if !strings.Contains(c.endpoints(Microsoft).Authorize, "contoso.onmicrosoft.com") {
		t.Fatal("configured Microsoft tenant not used in the authorize endpoint")
	}
	if _, err := (&Client{}).AuthorizeURL(Gmail, "s", "c", "r", ""); !errors.Is(err, ErrNotConfigured) {
		t.Fatalf("unconfigured: %v", err)
	}
}

func TestExchangeEnforcesPKCEAndSingleUseCodes(t *testing.T) {
	f := newIdP(t)
	c := f.client()
	ver, ch := NewPKCE()
	f.codes["code-1"] = ch
	tok, err := c.Exchange(context.Background(), Gmail, "code-1", ver, "https://app.example/cb")
	if err != nil || tok.Access != "at-code" || tok.Refresh != "rt-1" {
		t.Fatalf("%+v %v", tok, err)
	}
	id, err := IdentityFromIDToken(tok.IDToken)
	if err != nil || id.Email != "dana@example.com" {
		t.Fatalf("%+v %v", id, err)
	}
	if _, err := c.Exchange(context.Background(), Gmail, "code-1", ver, "x"); err == nil {
		t.Fatal("authorization code was accepted twice")
	}
	f.codes["code-2"] = ch
	if _, err := c.Exchange(context.Background(), Gmail, "code-2", "wrong-verifier", "x"); err == nil {
		t.Fatal("wrong PKCE verifier accepted")
	}
}

func TestRefreshErrorsAreClassified(t *testing.T) {
	f := newIdP(t)
	c := f.client()
	f.failNext = "invalid_grant"
	if _, err := c.Refresh(context.Background(), Microsoft, "rt-0"); !errors.Is(err, ErrGrantRevoked) {
		t.Fatalf("want ErrGrantRevoked, got %v", err)
	}
	f.failNext = "500"
	_, err := c.Refresh(context.Background(), Microsoft, "rt-0")
	if err == nil || errors.Is(err, ErrGrantRevoked) {
		t.Fatalf("a provider 500 must be transient, not a revoked grant: %v", err)
	}
	if strings.Contains(err.Error(), "<script>") {
		t.Fatalf("server-controlled text reached the error: %v", err)
	}
}

func TestIdentityFromIDTokenRejectsGarbage(t *testing.T) {
	for _, bad := range []string{"", "a.b", "a.!!!.c", "x." + base64.RawURLEncoding.EncodeToString([]byte(`{"email":"no-at-sign"}`)) + ".y",
		"x." + base64.RawURLEncoding.EncodeToString([]byte(`{"email":"a@b.com\r\nBcc: x@y.com"}`)) + ".y",
		"x." + base64.RawURLEncoding.EncodeToString([]byte(`{}`)) + ".y"} {
		if _, err := IdentityFromIDToken(bad); err == nil {
			t.Errorf("accepted %q", bad)
		}
	}
	ms := "x." + base64.RawURLEncoding.EncodeToString([]byte(`{"preferred_username":"Pat@Contoso.com"}`)) + ".y"
	if id, err := IdentityFromIDToken(ms); err != nil || id.Email != "pat@contoso.com" {
		t.Fatalf("%+v %v", id, err)
	}
}

func TestSourceRefreshesOnceUnderConcurrencyAndRotatesTheStoredToken(t *testing.T) {
	st := exttest.OpenStore(t)
	f := newIdP(t)
	ctx := context.Background()
	org, user := uuid.NewString(), uuid.NewString()
	a, err := st.CreateExtAccount(ctx, store.CreateExtAccountInput{
		OrgID: org, UserID: user, Provider: "microsoft", AuthKind: "oauth", Email: "pat@contoso.com", Username: "pat@contoso.com",
		Secret: "rt-0", IMAPHost: "outlook.office365.com", IMAPPort: 993, IMAPSecurity: "tls",
		SMTPHost: "smtp.office365.com", SMTPPort: 587, SMTPSecurity: "starttls"})
	if err != nil {
		t.Fatal(err)
	}
	src := &Source{Store: st, Client: f.client()}

	// Eight workers want a token at once (a sync, API actions, a send…). Microsoft
	// rotates refresh tokens, so two parallel refreshes would strand one on a dead
	// token. The row lock makes exactly one refresh happen.
	var wg sync.WaitGroup
	toks := make([]string, 8)
	for i := range toks {
		wg.Add(1)
		go func() {
			defer wg.Done()
			tok, err := src.AccessToken(ctx, org, a.ID)
			if err != nil {
				t.Error(err)
			}
			toks[i] = tok
		}()
	}
	wg.Wait()
	if n := f.refreshN.Load(); n != 1 {
		t.Fatalf("refreshed %d times concurrently, want exactly 1", n)
	}
	for _, tk := range toks {
		if tk != toks[0] || tk == "" {
			t.Fatalf("callers saw different tokens: %v", toks)
		}
	}
	// Cached: no further refresh.
	if tk, _ := src.AccessToken(ctx, org, a.ID); tk != toks[0] || f.refreshN.Load() != 1 {
		t.Fatalf("cache not used (refreshes=%d)", f.refreshN.Load())
	}
	// The ROTATED refresh token was persisted: the original is dead at the IdP.
	w, err := st.ExtAccountCreds(ctx, org, user, a.ID)
	if err != nil || w.Secret == "rt-0" || w.Secret == "" {
		t.Fatalf("rotated refresh token not stored: %q %v", w.Secret, err)
	}
	// A revoked grant surfaces as ErrGrantRevoked (→ needs_reauth), not as a transient error.
	_ = st.ReplaceExtAccountSecret(ctx, org, user, a.ID, "rt-dead")
	if _, err := src.AccessToken(ctx, org, a.ID); !errors.Is(err, ErrGrantRevoked) {
		t.Fatalf("want ErrGrantRevoked, got %v", err)
	}
}

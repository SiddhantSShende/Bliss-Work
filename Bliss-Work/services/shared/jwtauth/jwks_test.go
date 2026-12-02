package jwtauth

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
	"fmt"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"
)

// flakyJWKS answers 503 until `up` is set, then serves one Ed25519 key.
func flakyJWKS(t *testing.T) (url string, up *atomic.Bool, hits *atomic.Int32, priv ed25519.PrivateKey) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	up, hits = &atomic.Bool{}, &atomic.Int32{}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		hits.Add(1)
		if !up.Load() {
			http.Error(w, "starting", http.StatusServiceUnavailable)
			return
		}
		w.Header().Set("content-type", "application/json")
		fmt.Fprintf(w, `{"keys":[{"kty":"OKP","crv":"Ed25519","x":%q,"kid":"t","alg":"EdDSA","use":"sig"}]}`,
			base64.RawURLEncoding.EncodeToString(pub))
	}))
	t.Cleanup(srv.Close)
	return srv.URL, up, hits, priv
}

// The prod incident: the warm-up fails because auth-svc is not up yet. Once it
// is, the very next token must verify — not 15 minutes later.
func TestVerifierRecoversFromFailedWarmUp(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	claims := map[string]any{"org_id": "org-1", "username": "ada", "roles": []string{"member"}, "av": 1}
	tok := sign(t, priv, claims)

	if _, err := v.parse(context.Background(), tok); err == nil {
		t.Fatal("verified a token while the JWKS was unreachable")
	}
	up.Store(true)
	// Inside the retry interval the failure may stand; after it, one request heals the cache.
	time.Sleep(jwksRetryInterval + 100*time.Millisecond)
	c, err := v.parse(context.Background(), tok)
	if err != nil {
		t.Fatalf("still refused after the JWKS came up: %v", err)
	}
	if c.OrgID != "org-1" {
		t.Fatalf("org = %q", c.OrgID)
	}
}

// A flood of requests during an outage must not become a flood of JWKS fetches.
func TestForcedRefreshIsRateLimited(t *testing.T) {
	url, _, hits, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	tok := sign(t, priv, map[string]any{"org_id": "o", "av": 1})
	before := hits.Load()
	for i := 0; i < 200; i++ {
		_, _ = v.parse(context.Background(), tok)
	}
	if extra := hits.Load() - before; extra > 2 {
		t.Fatalf("%d JWKS fetches for 200 requests inside one retry interval; want <= 2", extra)
	}
}

// Recovery must not weaken verification: a token signed by another key is still refused.
func TestRecoveredVerifierStillRejectsForeignKey(t *testing.T) {
	url, up, _, _ := flakyJWKS(t)
	up.Store(true)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	_, other, _ := ed25519.GenerateKey(rand.Reader)
	if _, err := v.parse(context.Background(), sign(t, other, map[string]any{"org_id": "o", "av": 1})); err == nil {
		t.Fatal("accepted a token signed by an unknown key")
	}
}

func signCustom(t *testing.T, priv ed25519.PrivateKey, iss string, exp *time.Time) string {
	t.Helper()
	b := jwt.NewBuilder().Issuer(iss).Subject("user-1").IssuedAt(time.Now().Add(-time.Minute)).
		Claim("org_id", "org-1").Claim("av", 1)
	if exp != nil {
		b = b.Expiration(*exp)
	}
	tok, err := b.Build()
	if err != nil {
		t.Fatal(err)
	}
	raw, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv, jwtHeaderKID("t")))
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

// Recovery must never become leniency: with a healthy JWKS, every kind of bad token is still refused.
func TestVerifierRejectsExpiredWrongIssuerTamperedAndNoExpiry(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	up.Store(true)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	future, past := time.Now().Add(time.Hour), time.Now().Add(-time.Hour)

	if _, err := v.parse(ctx, signCustom(t, priv, "task-board", &future)); err != nil {
		t.Fatalf("control: a good token must verify: %v", err)
	}
	cases := map[string]string{
		"expired":      signCustom(t, priv, "task-board", &past),
		"wrong issuer": signCustom(t, priv, "someone-else", &future),
		"no exp":       signCustom(t, priv, "task-board", nil),
	}
	good := signCustom(t, priv, "task-board", &future)
	cases["tampered payload"] = good[:len(good)-6] + "AAAAAA" // corrupt the signature tail
	cases["garbage"] = "not.a.jwt"
	for name, tok := range cases {
		if _, err := v.parse(ctx, tok); err == nil {
			t.Errorf("%s: token was accepted", name)
		}
	}
}

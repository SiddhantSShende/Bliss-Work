package auth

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
	"github.com/lestrrat-go/jwx/v2/jws"
	"github.com/lestrrat-go/jwx/v2/jwt"
)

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

func mint(t *testing.T, priv ed25519.PrivateKey) string {
	t.Helper()
	tok, err := jwt.NewBuilder().Issuer("task-board").Subject("user-1").
		IssuedAt(time.Now()).Expiration(time.Now().Add(time.Hour)).
		Claim("org_id", "org-1").Claim("av", 1).Build()
	if err != nil {
		t.Fatal(err)
	}
	h := jws.NewHeaders()
	_ = h.Set(jws.KeyIDKey, "t")
	raw, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv, jws.WithProtectedHeaders(h)))
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

// The prod incident: ws-gateway booted before auth-svc, then refused every
// handshake ("cached object is not a Set") until the scheduled refresh ~15 min later.
func TestVerifierRecoversFromFailedWarmUp(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	tok := mint(t, priv)
	if _, err := v.Verify(context.Background(), tok); err == nil {
		t.Fatal("verified while the JWKS was unreachable")
	}
	up.Store(true)
	time.Sleep(jwksRetryInterval + 100*time.Millisecond)
	c, err := v.Verify(context.Background(), tok)
	if err != nil {
		t.Fatalf("still refused after the JWKS came up: %v", err)
	}
	if c.OrgID != "org-1" {
		t.Fatalf("org = %q", c.OrgID)
	}
}

func TestForcedRefreshIsRateLimited(t *testing.T) {
	url, _, hits, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	tok := mint(t, priv)
	before := hits.Load()
	for i := 0; i < 200; i++ {
		_, _ = v.Verify(context.Background(), tok)
	}
	if extra := hits.Load() - before; extra > 2 {
		t.Fatalf("%d JWKS fetches for 200 handshakes inside one retry interval; want <= 2", extra)
	}
}

func TestRecoveredVerifierStillRejectsForeignKey(t *testing.T) {
	url, up, _, _ := flakyJWKS(t)
	up.Store(true)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	_, other, _ := ed25519.GenerateKey(rand.Reader)
	if _, err := v.Verify(context.Background(), mint(t, other)); err == nil {
		t.Fatal("accepted a token signed by an unknown key")
	}
}

// Recovery must never become leniency: with a healthy JWKS, every kind of bad token is still refused.
func TestVerifierRejectsExpiredWrongIssuerTamperedAndGarbage(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	up.Store(true)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	sign := func(iss string, exp time.Time) string {
		tok, err := jwt.NewBuilder().Issuer(iss).Subject("user-1").IssuedAt(time.Now().Add(-time.Minute)).
			Expiration(exp).Claim("org_id", "org-1").Claim("av", 1).Build()
		if err != nil {
			t.Fatal(err)
		}
		h := jws.NewHeaders()
		_ = h.Set(jws.KeyIDKey, "t")
		raw, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv, jws.WithProtectedHeaders(h)))
		if err != nil {
			t.Fatal(err)
		}
		return string(raw)
	}
	good := sign("task-board", time.Now().Add(time.Hour))
	if _, err := v.Verify(ctx, good); err != nil {
		t.Fatalf("control: a good token must verify: %v", err)
	}
	bad := map[string]string{
		"expired":      sign("task-board", time.Now().Add(-time.Hour)),
		"wrong issuer": sign("someone-else", time.Now().Add(time.Hour)),
		"tampered":     good[:len(good)-6] + "AAAAAA",
		"garbage":      "not.a.jwt",
		"empty":        "",
	}
	for name, tok := range bad {
		if _, err := v.Verify(ctx, tok); err == nil {
			t.Errorf("%s: token was accepted", name)
		}
	}
}

package jwtauth

// HTTP-level view of the JWKS cold-start fix (jwks.go).
//
// messaging-svc and notification-svc re-export this package (internal/auth/auth.go is a pure
// alias) and mount Verifier.Middleware in front of every authenticated route, so the behaviour a
// user sees after a host reboot is decided here: 401 while auth-svc is still starting, then 200 on
// the very next request once it serves the JWKS, WITHOUT restarting the service.
//
// Uses only helpers that already exist in this package's tests (flakyJWKS, sign, noopNext).
// No Redis is configured, so the authz-version guard is a no-op (authzver.Guard.Check returns nil
// when it is not Enabled()).
//
// STATUS: written 2026-11-28 on a host where `go` is not installed and building is prohibited.
// It has NOT been compiled or run. Run: go test ./services/shared/jwtauth/... -race -count=1

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

// authedStatus sends one authenticated GET through h and returns the status code.
func authedStatus(h http.Handler, bearer string) int {
	req := httptest.NewRequest(http.MethodGet, "/api/v1/anything", nil)
	req.Header.Set("Authorization", "Bearer "+bearer)
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec.Code
}

func goodClaims() map[string]any {
	return map[string]any{"org_id": "org-1", "username": "ada", "roles": []string{"member"}, "av": 1}
}

// The production incident, through the real middleware: 401 during the outage, 200 afterwards.
func TestMiddlewareRecoversAfterJWKSOutageWithoutRestart(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	h := v.Middleware(noopNext())
	tok := sign(t, priv, goodClaims())

	if got := authedStatus(h, tok); got != http.StatusUnauthorized {
		t.Fatalf("during the outage: status = %d, want 401 (a token must never verify without a key set)", got)
	}

	up.Store(true)
	time.Sleep(jwksRetryInterval + 100*time.Millisecond)

	if got := authedStatus(h, tok); got != http.StatusOK {
		t.Fatalf("after the JWKS came up: status = %d, want 200 (cache stayed poisoned)", got)
	}
}

// Recovery is not leniency: after healing, a token signed by a different key is still 401.
func TestMiddlewareStillRejectsForeignKeyAfterRecovery(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	h := v.Middleware(noopNext())
	_, other, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	up.Store(true)
	time.Sleep(jwksRetryInterval + 100*time.Millisecond)

	if got := authedStatus(h, sign(t, priv, goodClaims())); got != http.StatusOK {
		t.Fatalf("control (right key) = %d, want 200", got)
	}
	if got := authedStatus(h, sign(t, other, goodClaims())); got != http.StatusUnauthorized {
		t.Fatalf("foreign key = %d, want 401", got)
	}
}

// An outage plus a request flood must not become a JWKS fetch flood (auth-svc is already struggling).
func TestMiddlewareOutageFloodIsRateLimited(t *testing.T) {
	url, _, hits, priv := flakyJWKS(t)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	h := v.Middleware(noopNext())
	tok := sign(t, priv, goodClaims())

	before := hits.Load()
	for i := 0; i < 200; i++ {
		if got := authedStatus(h, tok); got != http.StatusUnauthorized {
			t.Fatalf("request %d during the outage = %d, want 401", i, got)
		}
	}
	if extra := hits.Load() - before; extra > 2 {
		t.Fatalf("%d JWKS fetches for 200 requests inside one retry interval; want <= 2", extra)
	}
}

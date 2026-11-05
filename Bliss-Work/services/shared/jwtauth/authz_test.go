// authz_test.go — the stale-authorization check wired into Middleware, with a
// really signed token, a real JWKS endpoint and a REAL Redis
// (AUTHZ_TEST_REDIS_URL, default the scratch one).
package jwtauth

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"testing"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwk"
	"github.com/lestrrat-go/jwx/v2/jwt"
	"github.com/redis/go-redis/v9"

	"github.com/task-board/shared-authzver"
)

type fixture struct {
	v    *Verifier
	rdb  *redis.Client
	priv jwk.Key
}

func newFixture(t *testing.T) *fixture {
	t.Helper()
	url := os.Getenv("AUTHZ_TEST_REDIS_URL")
	if url == "" {
		url = "redis://127.0.0.1:55445/0"
	}
	opt, _ := redis.ParseURL(url)
	opt.ReadTimeout, opt.DialTimeout, opt.MaxRetries = 300*time.Millisecond, 300*time.Millisecond, 0
	rdb := redis.NewClient(opt)
	if err := rdb.FlushDB(context.Background()).Err(); err != nil {
		t.Skipf("no test redis: %v", err)
	}
	t.Cleanup(func() { rdb.FlushDB(context.Background()); rdb.Close() })

	pub, sk, _ := ed25519.GenerateKey(rand.Reader)
	priv, _ := jwk.FromRaw(sk)
	_ = priv.Set(jwk.KeyIDKey, "k1")
	_ = priv.Set(jwk.AlgorithmKey, jwa.EdDSA)
	pk, _ := jwk.FromRaw(pub)
	_ = pk.Set(jwk.KeyIDKey, "k1")
	_ = pk.Set(jwk.AlgorithmKey, jwa.EdDSA)
	set := jwk.NewSet()
	_ = set.AddKey(pk)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(set)
	}))
	t.Cleanup(srv.Close)

	t.Setenv("AUTHZ_REDIS_URL", "")
	t.Setenv("REDIS_URL", "")
	v, err := NewVerifier(context.Background(), srv.URL, "test-issuer")
	if err != nil {
		t.Fatal(err)
	}
	v.guard = authzver.New(rdb, "test")
	return &fixture{v: v, rdb: rdb, priv: priv}
}

func (f *fixture) token(t *testing.T, av any, roles ...string) string {
	t.Helper()
	b := jwt.NewBuilder().Subject("u1").Issuer("test-issuer").IssuedAt(time.Now()).Expiration(time.Now().Add(5*time.Minute)).
		Claim("org_id", "org-1").Claim("roles", roles)
	if av != nil {
		b = b.Claim("av", av)
	}
	tok, err := b.Build()
	if err != nil {
		t.Fatal(err)
	}
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, f.priv))
	if err != nil {
		t.Fatal(err)
	}
	return string(signed)
}

func (f *fixture) do(method, tok string) int {
	req := httptest.NewRequest(method, "/x", nil)
	req.Header.Set("Authorization", "Bearer "+tok)
	rec := httptest.NewRecorder()
	f.v.Middleware(noopNext()).ServeHTTP(rec, req)
	return rec.Code
}

func TestMiddlewareRejectsStaleAndAcceptsCurrent(t *testing.T) {
	f := newFixture(t)
	f.rdb.Set(context.Background(), authzver.SentinelKey, "1", time.Minute)
	f.rdb.Set(context.Background(), authzver.KeyPrefix+"u1", 4, 0)
	if c := f.do("GET", f.token(t, float64(4), "member")); c != 200 {
		t.Fatalf("current: %d", c)
	}
	for _, m := range []string{"GET", "POST"} {
		if c := f.do(m, f.token(t, float64(3), "org_admin")); c != 401 {
			t.Fatalf("stale %s: %d", m, c)
		}
	}
	if c := f.do("GET", f.token(t, nil, "member")); c != 401 {
		t.Fatalf("missing av: %d", c)
	}
	if c := f.do("GET", f.token(t, "4", "member")); c != 401 { // a string is not a version
		t.Fatalf("string av: %d", c)
	}
}

func TestMiddlewareFailsClosedWithoutASentinel(t *testing.T) {
	f := newFixture(t) // Redis is empty: flushed / replaced
	if c := f.do("GET", f.token(t, float64(1), "org_admin")); c != 503 {
		t.Fatalf("admin read: %d", c)
	}
	if c := f.do("POST", f.token(t, float64(1), "member")); c != 503 {
		t.Fatalf("member write: %d", c)
	}
	if c := f.do("GET", f.token(t, float64(1), "member")); c != 200 {
		t.Fatalf("documented member-read fallback: %d", c)
	}
}

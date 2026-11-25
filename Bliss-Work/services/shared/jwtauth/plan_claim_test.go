package jwtauth

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
	"fmt"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"
)

// The additive Plan claim: present, absent (every token minted before it existed),
// empty and malformed must all verify exactly as before, and nothing else about
// the verified identity may change.
func newTestVerifier(t *testing.T) (*Verifier, ed25519.PrivateKey) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("content-type", "application/json")
		fmt.Fprintf(w, `{"keys":[{"kty":"OKP","crv":"Ed25519","x":%q,"kid":"t","alg":"EdDSA","use":"sig"}]}`,
			base64.RawURLEncoding.EncodeToString(pub))
	}))
	t.Cleanup(srv.Close)
	v, err := NewVerifier(context.Background(), srv.URL, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	return v, priv
}

func sign(t *testing.T, priv ed25519.PrivateKey, claims map[string]any) string {
	t.Helper()
	b := jwt.NewBuilder().Issuer("task-board").Subject("user-1").IssuedAt(time.Now()).Expiration(time.Now().Add(time.Hour))
	for k, v := range claims {
		b = b.Claim(k, v)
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

func TestPlanClaimExtractionAndBackwardCompatibility(t *testing.T) {
	v, priv := newTestVerifier(t)
	base := map[string]any{"org_id": "org-1", "username": "ada", "roles": []string{"member", "org_admin"}, "av": 7}
	with := func(extra map[string]any) map[string]any {
		m := map[string]any{}
		for k, val := range base {
			m[k] = val
		}
		for k, val := range extra {
			m[k] = val
		}
		return m
	}
	cases := []struct {
		name  string
		extra map[string]any
		plan  string
	}{
		{"enterprise", map[string]any{"plan": "enterprise"}, "enterprise"},
		{"free", map[string]any{"plan": "free"}, "free"},
		{"standard", map[string]any{"plan": "standard"}, "standard"},
		{"absent (pre-Plan token)", nil, ""},
		{"empty", map[string]any{"plan": ""}, ""},
		{"wrong type is ignored, not trusted", map[string]any{"plan": 42}, ""},
		{"null", map[string]any{"plan": nil}, ""},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			claims, err := v.parse(context.Background(), sign(t, priv, with(c.extra)))
			if err != nil {
				t.Fatalf("a token that verified before must still verify: %v", err)
			}
			if claims.Plan != c.plan {
				t.Errorf("Plan = %q, want %q", claims.Plan, c.plan)
			}
			// Nothing else about the identity moved.
			if claims.UserID != "user-1" || claims.OrgID != "org-1" || claims.Username != "ada" || claims.AuthzVersion != 7 ||
				len(claims.Roles) != 2 || claims.Roles[0] != "member" || claims.Roles[1] != "org_admin" {
				t.Errorf("identity changed: %+v", claims)
			}
		})
	}
}

func TestPlanClaimDoesNotRelaxExistingValidation(t *testing.T) {
	v, priv := newTestVerifier(t)
	// A plan claim cannot stand in for a missing org or subject.
	if _, err := v.parse(context.Background(), sign(t, priv, map[string]any{"plan": "enterprise"})); err == nil {
		t.Fatal("token without org_id was accepted")
	}
	// Wrong issuer / expired / unsigned still fail whatever the plan says.
	other, _ := jwt.NewBuilder().Issuer("someone-else").Subject("u").Claim("org_id", "o").Claim("plan", "enterprise").
		IssuedAt(time.Now()).Expiration(time.Now().Add(time.Hour)).Build()
	raw, _ := jwt.Sign(other, jwt.WithKey(jwa.EdDSA, priv, jwtHeaderKID("t")))
	if _, err := v.parse(context.Background(), string(raw)); err == nil {
		t.Fatal("wrong issuer accepted")
	}
	expired, _ := jwt.NewBuilder().Issuer("task-board").Subject("u").Claim("org_id", "o").Claim("plan", "enterprise").
		IssuedAt(time.Now().Add(-2 * time.Hour)).Expiration(time.Now().Add(-time.Hour)).Build()
	raw, _ = jwt.Sign(expired, jwt.WithKey(jwa.EdDSA, priv, jwtHeaderKID("t")))
	if _, err := v.parse(context.Background(), string(raw)); err == nil {
		t.Fatal("expired token accepted")
	}
	// A token signed by a different key is rejected even though it claims enterprise.
	_, rogue, _ := ed25519.GenerateKey(rand.Reader)
	if _, err := v.parse(context.Background(), sign(t, rogue, map[string]any{"org_id": "o", "plan": "enterprise"})); err == nil {
		t.Fatal("token signed by an unknown key accepted")
	}
}

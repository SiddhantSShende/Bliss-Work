package auth

// `exp` handling of the platform-token verifier. Tokens are signed with a throwaway Ed25519 key and a local JWKS;
// payloads are written as raw JSON so malformed `exp` values (null, string, object) can be produced, which the
// jwt builder would refuse to build. The same fixture names and expectations are listed in
// code-quality-audit-2026-12-07/PARITY-MATRIX.md for the Rust verifier (bliss-auth jwt.rs).

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jws"
)

func signRaw(t *testing.T, priv any, payload string) string {
	t.Helper()
	h := jws.NewHeaders()
	_ = h.Set(jws.KeyIDKey, "t")
	raw, err := jws.Sign([]byte(payload), jws.WithKey(jwa.EdDSA, priv, jws.WithProtectedHeaders(h)))
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

func TestVerifyExpClaimFixtures(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	up.Store(true)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().Unix()
	base := func(iss, exp string) string {
		e := ""
		if exp != "" {
			e = `,"exp":` + exp
		}
		return fmt.Sprintf(`{"iss":%q,"sub":"user-1","org_id":"org-1","av":1,"iat":%d%s}`, iss, now-60, e)
	}
	n := func(d int64) string { return fmt.Sprint(now + d) }

	cases := []struct {
		name    string
		payload string
		accept  bool
	}{
		{"valid_future", base("task-board", n(3600)), true},
		{"valid_float_numericdate", base("task-board", fmt.Sprintf("%d.5", now+3600)), true},
		{"missing_exp", base("task-board", ""), false},
		{"exp_zero", base("task-board", "0"), false},
		{"exp_zero_float", base("task-board", "0.0"), false},
		{"exp_negative", base("task-board", "-1"), false},
		{"exp_null", base("task-board", "null"), false},
		// A numeric STRING is converted by jwx and enforced at its real value, exactly like PyJWT (int()) and the
		// Rust verifier (py_int), so all three agree. Tightening it to RFC 7519 strictness is an owner decision (P-N2).
		{"exp_numeric_string_future_same_as_python_and_rust", base("task-board", `"`+n(3600)+`"`), true},
		{"exp_numeric_string_expired", base("task-board", `"`+n(-3600)+`"`), false},
		{"exp_string_garbage", base("task-board", `"soon"`), false},
		{"exp_bool", base("task-board", "true"), false},
		{"exp_object", base("task-board", `{"v":1}`), false},
		{"exp_array", base("task-board", "[1]"), false},
		{"expired_120s", base("task-board", n(-120)), false},
		{"expired_1h", base("task-board", n(-3600)), false},
		// 30 s acceptable skew, unchanged by this change. Edges are tested with a 5 s margin because exp has
		// one-second resolution and the verifier reads the clock itself.
		{"skew_inside_25s_ago", base("task-board", n(-25)), true},
		{"skew_outside_35s_ago", base("task-board", n(-35)), false},
		{"wrong_issuer", base("someone-else", n(3600)), false},
		{"missing_issuer", fmt.Sprintf(`{"sub":"user-1","org_id":"org-1","iat":%d,"exp":%d}`, now-60, now+3600), false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			claims, err := v.Verify(context.Background(), signRaw(t, priv, c.payload))
			if c.accept {
				if err != nil {
					t.Fatalf("must be accepted: %v", err)
				}
				if claims.Expiry.IsZero() || claims.UserID != "user-1" || claims.OrgID != "org-1" {
					t.Fatalf("accepted with wrong claims: %+v", claims)
				}
				return
			}
			if err == nil {
				t.Fatalf("must be rejected, but verified: %+v", claims)
			}
			if claims != nil {
				t.Fatalf("a rejected token must not yield claims: %+v", claims)
			}
			// the error text is logged by callers: it must not echo the token
			if strings.Contains(err.Error(), c.payload) {
				t.Fatalf("error echoes the payload: %v", err)
			}
		})
	}
}

func TestVerifyExpFixtureRejectsBadSignatureEvenWithGoodExp(t *testing.T) {
	url, up, _, priv := flakyJWKS(t)
	up.Store(true)
	v, err := NewVerifier(context.Background(), url, "task-board")
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().Unix()
	good := signRaw(t, priv, fmt.Sprintf(`{"iss":"task-board","sub":"u","org_id":"o","iat":%d,"exp":%d}`, now-60, now+3600))
	if _, err := v.Verify(context.Background(), good); err != nil {
		t.Fatalf("control: %v", err)
	}
	if _, err := v.Verify(context.Background(), good[:len(good)-6]+"AAAAAA"); err == nil {
		t.Fatal("tampered signature accepted")
	}
	// an exp-less token with a valid signature from an UNKNOWN key stays rejected for the signature, too
	_, other, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := v.Verify(context.Background(), signRaw(t, other, fmt.Sprintf(`{"iss":"task-board","sub":"u","org_id":"o","iat":%d,"exp":%d}`, now-60, now+3600))); err == nil {
		t.Fatal("unknown key accepted")
	}
}

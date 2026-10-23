package push

import (
	"crypto/ed25519"
	"encoding/base64"
	"testing"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"
)

func genKeypair(t *testing.T) (ed25519.PublicKey, ed25519.PrivateKey) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatalf("generate key: %v", err)
	}
	return pub, priv
}

var testBody = []byte(`{"broadcast":{"userIds":["u1"],"payload":{"type":"presence.online"}}}`)

// signClaims signs a hand-built token, so tests can omit or distort claims that
// MintPushJWT always sets correctly.
func signClaims(t *testing.T, priv ed25519.PrivateKey, mutate func(*jwt.Builder) *jwt.Builder) string {
	t.Helper()
	b := jwt.NewBuilder().
		Issuer("ws-gateway").
		Audience([]string{pushJWTAudience}).
		Subject(CallerDeliverySvc).
		JwtID("jti-1").
		IssuedAt(time.Now()).
		Expiration(time.Now().Add(pushJWTTTL)).
		Claim(bodyHashClaim, BodyHash(testBody))
	tok, err := mutate(b).Build()
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv))
	if err != nil {
		t.Fatalf("sign: %v", err)
	}
	return string(signed)
}

func same(b *jwt.Builder) *jwt.Builder { return b }

// A token signed with one role's key but carrying another role's `sub` is
// rejected: identity comes from the key, and the claim must agree with it.
func TestVerifyPushJWT_ForgedSubjectRejected(t *testing.T) {
	pubDelivery, privDelivery := genKeypair(t)
	pubPeer, _ := genKeypair(t)
	keys := map[string]ed25519.PublicKey{CallerDeliverySvc: pubDelivery, CallerGatewayPeer: pubPeer}
	tok := signClaims(t, privDelivery, func(b *jwt.Builder) *jwt.Builder { return b.Subject(CallerGatewayPeer) })
	if _, err := VerifyPushJWT(tok, keys, testBody); err == nil {
		t.Fatal("a delivery-svc-signed token claiming to be the gateway peer must be rejected")
	}
}

func TestMintAndVerifyPushJWT_RoundTrip(t *testing.T) {
	pub, priv := genKeypair(t)
	tok, err := MintPushJWT(CallerGatewayPeer, priv, testBody)
	if err != nil {
		t.Fatalf("mint: %v", err)
	}
	claims, err := VerifyPushJWT(tok, map[string]ed25519.PublicKey{CallerGatewayPeer: pub}, testBody)
	if err != nil {
		t.Fatalf("verify: %v", err)
	}
	if claims.Role != CallerGatewayPeer || claims.ID == "" || claims.Expires.IsZero() {
		t.Fatalf("got %+v, want gateway-peer role with an id and expiry", claims)
	}
}

// A token is bound to the body it was minted for.
func TestVerifyPushJWT_BodyMismatchRejected(t *testing.T) {
	pub, priv := genKeypair(t)
	tok, err := MintPushJWT(CallerGatewayPeer, priv, testBody)
	if err != nil {
		t.Fatalf("mint: %v", err)
	}
	other := []byte(`{"broadcast":{"userIds":["victim"],"payload":{"type":"presence.offline"}}}`)
	if _, err := VerifyPushJWT(tok, map[string]ed25519.PublicKey{CallerGatewayPeer: pub}, other); err == nil {
		t.Fatal("a token must not authorize a different body")
	}
}

// A validly signed token that omits or distorts a required claim is rejected.
func TestVerifyPushJWT_RequiredClaims(t *testing.T) {
	pub, priv := genKeypair(t)
	keys := map[string]ed25519.PublicKey{CallerDeliverySvc: pub}
	cases := map[string]func(*jwt.Builder) *jwt.Builder{
		"no body hash": func(b *jwt.Builder) *jwt.Builder { return b.Claim(bodyHashClaim, "") },
		"no jti":       func(b *jwt.Builder) *jwt.Builder { return b.JwtID("") },
		"no iat":       func(b *jwt.Builder) *jwt.Builder { return b.IssuedAt(time.Time{}) },
		"too long":     func(b *jwt.Builder) *jwt.Builder { return b.Expiration(time.Now().Add(time.Hour)) },
		"wrong issuer": func(b *jwt.Builder) *jwt.Builder { return b.Issuer("someone-else") },
	}
	for name, mutate := range cases {
		if _, err := VerifyPushJWT(signClaims(t, priv, mutate), keys, testBody); err == nil {
			t.Errorf("%s: expected rejection", name)
		}
	}
	if _, err := VerifyPushJWT(signClaims(t, priv, same), keys, testBody); err != nil {
		t.Fatalf("control token should verify: %v", err)
	}
}

// A token signed by a key not in the configured set verifies against nothing.
func TestVerifyPushJWT_UnknownSignerRejected(t *testing.T) {
	_, privUnknown := genKeypair(t)
	pubKnown, _ := genKeypair(t)
	tok, err := MintPushJWT(CallerDeliverySvc, privUnknown, testBody)
	if err != nil {
		t.Fatalf("mint: %v", err)
	}
	if _, err := VerifyPushJWT(tok, map[string]ed25519.PublicKey{CallerDeliverySvc: pubKnown}, testBody); err == nil {
		t.Fatal("expected verification failure for a signer outside the configured key set")
	}
}

// Expired tokens are rejected.
func TestVerifyPushJWT_ExpiredRejected(t *testing.T) {
	pub, priv := genKeypair(t)
	tok, err := jwt.NewBuilder().
		Issuer("ws-gateway").
		Audience([]string{pushJWTAudience}).
		Subject(CallerDeliverySvc).
		IssuedAt(time.Now().Add(-2 * time.Minute)).
		Expiration(time.Now().Add(-1 * time.Minute)).
		Build()
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv))
	if err != nil {
		t.Fatalf("sign: %v", err)
	}
	if _, err := VerifyPushJWT(string(signed), map[string]ed25519.PublicKey{CallerDeliverySvc: pub}, testBody); err == nil {
		t.Fatal("expected expired token to be rejected")
	}
}

// Wrong audience is rejected even with a signature that otherwise verifies.
func TestVerifyPushJWT_WrongAudienceRejected(t *testing.T) {
	pub, priv := genKeypair(t)
	tok, err := jwt.NewBuilder().
		Issuer("ws-gateway").
		Audience([]string{"some-other-endpoint"}).
		Subject(CallerDeliverySvc).
		IssuedAt(time.Now()).
		Expiration(time.Now().Add(pushJWTTTL)).
		Build()
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv))
	if err != nil {
		t.Fatalf("sign: %v", err)
	}
	if _, err := VerifyPushJWT(string(signed), map[string]ed25519.PublicKey{CallerDeliverySvc: pub}, testBody); err == nil {
		t.Fatal("expected wrong-audience token to be rejected")
	}
}

// Missing credential (empty token) and missing dependency (no verify keys
// configured at all) both fail closed.
func TestVerifyPushJWT_MissingCredentialOrKeysFailsClosed(t *testing.T) {
	pub, _ := genKeypair(t)
	if _, err := VerifyPushJWT("", map[string]ed25519.PublicKey{CallerDeliverySvc: pub}, testBody); err == nil {
		t.Fatal("expected empty token to be rejected")
	}
	priv := ed25519.NewKeyFromSeed(make([]byte, ed25519.SeedSize))
	tok, err := MintPushJWT(CallerDeliverySvc, priv, testBody)
	if err != nil {
		t.Fatalf("mint: %v", err)
	}
	if _, err := VerifyPushJWT(tok, nil, testBody); err == nil {
		t.Fatal("expected verification with no configured keys at all to fail closed")
	}
}

// ParseEd25519PrivateKey/PublicKey round-trip base64 seeds and reject garbage.
func TestParseEd25519Keys(t *testing.T) {
	pub, priv := genKeypair(t)
	seed := priv.Seed()
	b64 := b64Encode(seed)
	parsedPriv, err := ParseEd25519PrivateKey(b64)
	if err != nil {
		t.Fatalf("parse priv: %v", err)
	}
	if !parsedPriv.Public().(ed25519.PublicKey).Equal(pub) {
		t.Fatal("parsed private key does not match the original keypair's public key")
	}

	pubB64 := b64Encode(pub)
	parsedPub, err := ParseEd25519PublicKey(pubB64)
	if err != nil {
		t.Fatalf("parse pub: %v", err)
	}
	if !parsedPub.Equal(pub) {
		t.Fatal("parsed public key mismatch")
	}

	if _, err := ParseEd25519PrivateKey("not-valid-base64!!"); err == nil {
		t.Fatal("expected garbage input to fail to parse")
	}
	if _, err := ParseEd25519PublicKey(b64Encode([]byte("too-short"))); err == nil {
		t.Fatal("expected wrong-length key to fail to parse")
	}
}

func b64Encode(b []byte) string {
	return base64.StdEncoding.EncodeToString(b)
}

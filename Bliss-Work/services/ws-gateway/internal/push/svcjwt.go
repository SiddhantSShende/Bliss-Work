package push

import (
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"errors"
	"fmt"
	"time"

	"github.com/lestrrat-go/jwx/v2/jwa"
	"github.com/lestrrat-go/jwx/v2/jwt"
)

// ── Why this exists ──────────────────────────────────────────────────────────
// Batch 2 (see batch-2-push-auth-fix.md) scoped what an authenticated /internal/push
// caller may DO by role, but the role itself came from X-Internal-Caller, a
// plain header the caller sets on its own request — a claim, not a credential.
// Anyone holding WS_GATEWAY_INTERNAL_TOKEN (necessarily true of both legitimate
// callers, and of anything that compromises either of them) could already set
// that header to either value; nothing cryptographically bound it to who was
// actually on the other end of the connection.
//
// This file adds a second, independent factor: a short-lived JWT, signed with
// an Ed25519 key that only ONE role's deployment ever holds, verified against
// that role's public key. The role returned by VerifyPushJWT is the public key
// that verified the signature — never a claim carried inside the token — so a
// caller that holds only delivery-svc's private key cannot mint a token that
// verifies as ws-gateway-peer merely by writing a different `sub`.
//
// ── Why Ed25519 JWTs signed locally, and not the existing JWKS verifier ─────
// internal/auth.Verifier already does exactly this kind of verification, but
// for a different credential: USER access tokens, minted by auth-svc, fetched
// from auth-svc's JWKS over the network. Reusing it here would make every
// gateway-to-gateway push and every delivery-svc push depend on auth-svc being
// reachable — a new runtime dependency this endpoint has never had, for two
// callers that are not users and that auth-svc has no concept of minting
// service credentials for today (confirmed: no service-account/internal-JWT
// minting path exists anywhere in auth-svc's codebase). Standing one up would
// be new infrastructure, which the task explicitly treats as a blocker
// requiring approval rather than something to improvise.
//
// What this does instead costs nothing new: the jwx/v2 library is already a
// dependency of this exact module (internal/auth imports it), Ed25519
// keypairs need no CA or external service, and delivery-svc / the gateway
// peer binaries are built and deployed from this same module already (see
// push.go's module-boundary doc comment) — so a signing key configured on one
// side and a verify key configured on the other is the same deployment
// mechanism (one more env var per process) already used for
// WS_GATEWAY_INTERNAL_TOKEN, not a new system.
//
// ── Migration posture ────────────────────────────────────────────────────────
// The signed path is the only default. The shared-token + header path is a
// legacy fallback that must be switched on explicitly
// (WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH) and is refused outright for any role that
// has a verify key configured, so a caller cannot dodge the signature by
// simply not sending one. See internal/server/push.go's handlePush.
//
// ── What a token binds (phase 2) ─────────────────────────────────────────────
// Besides issuer, audience, signature and expiry, the verifier now requires:
//   - bh: base64url SHA-256 of the exact request body, so a token captured for
//     one batch cannot be attached to a different payload or recipient list;
//   - jti: a unique id, which handlePush refuses to accept twice (ReplayGuard);
//   - iat/exp no more than pushJWTMaxLifetime apart, so a leaked token has a
//     short life whatever a (compromised) signer put in it;
//   - sub equal to the role of the key that verified it.

// PushJWTHeader carries the signed credential, independent of CallerHeader.
const PushJWTHeader = "X-Internal-Push-JWT" //nolint:gosec // G101: header name, not a credential

// pushJWTAudience scopes these tokens to this one endpoint, so a credential
// minted for some other internal purpose (now or in the future) cannot be
// replayed here, and vice versa.
const pushJWTAudience = "ws-gateway-internal-push"

// bodyHashClaim is the private claim binding a token to its request body.
const bodyHashClaim = "bh"

// pushJWTTTL is deliberately short: this token is minted fresh for every
// outbound push (see Client.SendTo), never cached, so there is no benefit to
// a longer window — only a larger replay-if-intercepted blast radius.
const pushJWTTTL = 30 * time.Second

// pushJWTMaxLifetime is the longest exp-iat the verifier accepts. Well above
// pushJWTTTL so clock handling cannot reject a legitimate token, far below
// anything that would make a leaked token worth keeping.
const pushJWTMaxLifetime = 60 * time.Second

// pushJWTSkew is the clock skew tolerated between caller and gateway.
const pushJWTSkew = 5 * time.Second

// BodyHash is the value carried in a push token's bh claim for body.
func BodyHash(body []byte) string {
	sum := sha256.Sum256(body)
	return base64.RawURLEncoding.EncodeToString(sum[:])
}

// ParseEd25519PrivateKey decodes a base64 (standard, unpadded-or-padded, both
// accepted) 32-byte Ed25519 seed, as produced by ed25519.GenerateKey and
// stored in e.g. WS_GATEWAY_PUSH_SIGNING_KEY.
func ParseEd25519PrivateKey(b64 string) (ed25519.PrivateKey, error) {
	raw, err := decodeKeyB64(b64)
	if err != nil {
		return nil, fmt.Errorf("push: decode signing key: %w", err)
	}
	switch len(raw) {
	case ed25519.SeedSize:
		return ed25519.NewKeyFromSeed(raw), nil
	case ed25519.PrivateKeySize:
		return ed25519.PrivateKey(raw), nil
	default:
		return nil, fmt.Errorf("push: signing key must be %d or %d bytes, got %d", ed25519.SeedSize, ed25519.PrivateKeySize, len(raw))
	}
}

// ParseEd25519PublicKey decodes a base64 32-byte Ed25519 public key, as
// produced by ed25519.GenerateKey (or derived from the seed held by the
// matching signer) and stored in e.g. WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC.
func ParseEd25519PublicKey(b64 string) (ed25519.PublicKey, error) {
	raw, err := decodeKeyB64(b64)
	if err != nil {
		return nil, fmt.Errorf("push: decode verify key: %w", err)
	}
	if len(raw) != ed25519.PublicKeySize {
		return nil, fmt.Errorf("push: verify key must be %d bytes, got %d", ed25519.PublicKeySize, len(raw))
	}
	return ed25519.PublicKey(raw), nil
}

func decodeKeyB64(b64 string) ([]byte, error) {
	if raw, err := base64.StdEncoding.DecodeString(b64); err == nil {
		return raw, nil
	}
	return base64.RawStdEncoding.DecodeString(b64)
}

// MintPushJWT builds and signs a short-lived credential asserting role,
// signed by priv and bound to body (the exact bytes of the request it
// accompanies). The `sub` claim is informational only (useful in logs to
// see what a caller THINKS it is) — the authoritative role, on the verifying
// side, is whichever public key validated the signature, never this claim.
//
// Exported so tests in other packages (e.g. internal/server's handlePush
// tests) can mint credentials directly without going through a live HTTP
// round-trip; Client.SendTo is the only production caller.
func MintPushJWT(role string, priv ed25519.PrivateKey, body []byte) (string, error) {
	now := time.Now()
	jti := make([]byte, 16)
	if _, err := rand.Read(jti); err != nil {
		return "", fmt.Errorf("push: jti: %w", err)
	}
	tok, err := jwt.NewBuilder().
		Issuer("ws-gateway").
		Audience([]string{pushJWTAudience}).
		Subject(role).
		JwtID(base64.RawURLEncoding.EncodeToString(jti)).
		IssuedAt(now).
		Expiration(now.Add(pushJWTTTL)).
		Claim(bodyHashClaim, BodyHash(body)).
		Build()
	if err != nil {
		return "", fmt.Errorf("push: build jwt: %w", err)
	}
	signed, err := jwt.Sign(tok, jwt.WithKey(jwa.EdDSA, priv))
	if err != nil {
		return "", fmt.Errorf("push: sign jwt: %w", err)
	}
	return string(signed), nil
}

// PushClaims is what a verified push token established.
type PushClaims struct {
	// Role is the caller role whose public key verified the signature.
	Role string
	// ID and Expires identify the token for replay detection.
	ID      string
	Expires time.Time
}

// VerifyPushJWT checks token's signature against each candidate key in turn
// and, for the key that verifies it, checks every required claim against body.
//
// This is the cryptographic source of truth for caller identity: the
// returned role is never read out of the token's own claims, only out of
// which caller's public key the signature matches — and the token's `sub`
// must agree with it, so a signer cannot present itself as another role.
//
// Fails closed: an empty token, an empty key set, a signature that matches no
// configured key, an expired or over-long-lived token, a wrong audience or
// issuer, a missing jti, or a body hash that does not match body all return an
// error and no claims. Once a key has verified the signature, a claim failure
// is final — other keys are not tried.
func VerifyPushJWT(token string, keys map[string]ed25519.PublicKey, body []byte) (PushClaims, error) {
	if token == "" {
		return PushClaims{}, errors.New("push: empty jwt")
	}
	if len(keys) == 0 {
		return PushClaims{}, errors.New("push: no verify keys configured")
	}
	var lastErr error = errors.New("push: signature did not match any configured key")
	for role, pub := range keys {
		parsed, err := jwt.Parse(
			[]byte(token),
			jwt.WithKey(jwa.EdDSA, pub),
			jwt.WithValidate(true),
			jwt.WithIssuer("ws-gateway"),
			jwt.WithAudience(pushJWTAudience),
			jwt.WithAcceptableSkew(pushJWTSkew),
		)
		if err != nil {
			// Wrong key for this token (or truly invalid) — try the next
			// candidate rather than failing on the first mismatch.
			lastErr = err
			continue
		}
		return checkPushClaims(role, parsed, body)
	}
	return PushClaims{}, fmt.Errorf("push: jwt verification failed: %w", lastErr)
}

// checkPushClaims enforces the claims signature validation does not: the ones a
// valid signer must still have set correctly.
func checkPushClaims(role string, tok jwt.Token, body []byte) (PushClaims, error) {
	if tok.Subject() != role {
		return PushClaims{}, errors.New("push: jwt subject does not match signing key role")
	}
	if tok.JwtID() == "" {
		return PushClaims{}, errors.New("push: jwt has no jti")
	}
	iat, exp := tok.IssuedAt(), tok.Expiration()
	if iat.IsZero() || exp.IsZero() || exp.Sub(iat) > pushJWTMaxLifetime {
		return PushClaims{}, errors.New("push: jwt lifetime missing or too long")
	}
	bh, _ := tok.Get(bodyHashClaim)
	got, _ := bh.(string)
	if subtle.ConstantTimeCompare([]byte(got), []byte(BodyHash(body))) != 1 {
		return PushClaims{}, errors.New("push: jwt is not bound to this request body")
	}
	return PushClaims{Role: role, ID: tok.JwtID(), Expires: exp}, nil
}

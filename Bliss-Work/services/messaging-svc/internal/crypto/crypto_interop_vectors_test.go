package crypto

// Go-side half of the Python <-> Go at-rest-encryption interoperability
// contract (see services/shared/crypto/tests/test_crypto_interop_vectors.py
// for the Python half and the full rationale).
//
// NOT YET EXECUTED. This file was written during a read-only-constrained
// audit pass in an environment with no `go` toolchain available (confirmed:
// `go version` / `which go` both failed). It compiles against the existing
// crypto.go API as read, mirrors crypto_test.go's conventions (package-level
// test, same-package access to unexported helpers like newGCM and
// DevKEKProvider.kek), and MUST be run with `go test ./...` from
// services/messaging-svc before being trusted. Do not report these cases as
// passing until that has actually happened.
//
// NON-PRODUCTION TEST MATERIAL: every key/nonce/passphrase/salt/DEK below is
// a fixed, public vector with no connection to any real secret, and is
// IDENTICAL byte-for-byte to the constants in the Python twin file so both
// sides are provably testing the same bytes.

import (
	"bytes"
	"context"
	"encoding/hex"
	"strings"
	"testing"
	"time"

	"golang.org/x/crypto/argon2"
)

// ── Fixed, non-production vectors (shared with the Python test file) ───────
var (
	ivKey  = mustSeqBytes(32) // 0x00..0x1f — NOT a real DEK
	ivNonc = mustSeqBytes(12) // 0x00..0x0b
)

const (
	ivOrgA = "11111111-1111-1111-1111-111111111111"
	ivOrgB = "22222222-2222-2222-2222-222222222222"
	ivPT   = "blisswork-interop-fixture"
	ivVer  = 7

	ivBlobHex = "010007000102030405060708090a0b" +
		"256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"
	ivTamperedBlobHex = "010007000102030405060708090a0b" +
		"256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db9"
	ivBlobV0Hex = "010000000102030405060708090a0b" +
		"256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"
	ivBlobV65535Hex = "01ffff000102030405060708090a0b" +
		"256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"

	// Argon2id KEK derivation vector (test-only passphrase/salt — never a
	// real secret). Must match crypto.py's kdfTimeCost/kdfMemoryKiB/
	// kdfParallel/kdfKeyLen constants exactly, or this KEK will differ.
	ivKEKPassphrase = "interop-test-passphrase-not-production"
	ivKEKSalt       = "interop-test-salt-16bytes-min!!!"
	ivKEKHex        = "6939f78cc09e26a797a45a5b138ab5e2e9e9dc0c2e7b53c0f6ca1e9d8a536d6c"

	ivWrapNonceHex  = "6465666768696a6b6c6d6e6f"
	ivWrappedDEKHex = "6465666768696a6b6c6d6e6f" +
		"cdc071a949aeb38510652285e1512b1a9e4e168e93fe32c3a1372ddf9eeb257280cc91c0b2491895f62e8b7066abf58a"
)

func mustSeqBytes(n int) []byte {
	b := make([]byte, n)
	for i := range b {
		b[i] = byte(i)
	}
	return b
}

func mustHex(t *testing.T, s string) []byte {
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatalf("bad test hex %q: %v", s, err)
	}
	return b
}

// ── 1. Bidirectional ciphertext interoperability ────────────────────────────

// TestFixedVectorDecryptsWithCorrectHeaderAndPlaintext decrypts the exact
// same hex string the Python twin test of the same name decrypts, proving
// crypto.go's header/nonce/AAD layout matches crypto.py's byte-for-byte.
func TestFixedVectorDecryptsWithCorrectHeaderAndPlaintext(t *testing.T) {
	blob := mustHex(t, ivBlobHex)
	if blob[0] != fmtV1 {
		t.Fatalf("fmt byte = %#x, want %#x", blob[0], fmtV1)
	}
	version := int(blob[1])<<8 | int(blob[2])
	if version != ivVer {
		t.Fatalf("version = %d, want %d", version, ivVer)
	}
	nonce, ct := blob[headerLen:headerLen+nonceLen], blob[headerLen+nonceLen:]
	if !bytes.Equal(nonce, ivNonc) {
		t.Fatalf("nonce mismatch")
	}
	gcm, err := newGCM(ivKey)
	if err != nil {
		t.Fatal(err)
	}
	pt, err := gcm.Open(nil, nonce, ct, []byte(ivOrgA))
	if err != nil {
		t.Fatalf("decrypt failed: %v", err)
	}
	if string(pt) != ivPT {
		t.Fatalf("plaintext = %q, want %q", pt, ivPT)
	}
}

// TestGoProducesTheSameBlobAPythonTestWouldConsume re-encrypts the same
// (key, nonce, org, plaintext, version) and reproduces ivBlobHex exactly —
// the fixture the Python-side test decrypts.
func TestGoProducesTheSameBlobAPythonTestWouldConsume(t *testing.T) {
	gcm, err := newGCM(ivKey)
	if err != nil {
		t.Fatal(err)
	}
	ct := gcm.Seal(nil, ivNonc, []byte(ivPT), []byte(ivOrgA))
	blob := append([]byte{fmtV1, byte(ivVer >> 8), byte(ivVer)}, ivNonc...)
	blob = append(blob, ct...)
	if hex.EncodeToString(blob) != ivBlobHex {
		t.Fatalf("blob = %s, want %s", hex.EncodeToString(blob), ivBlobHex)
	}
}

// ── 2. Authenticated tamper rejection ───────────────────────────────────────

func TestTamperedCiphertextRejectedAndNeverReturnsPlaintext(t *testing.T) {
	blob := mustHex(t, ivTamperedBlobHex)
	nonce, ct := blob[headerLen:headerLen+nonceLen], blob[headerLen+nonceLen:]
	gcm, err := newGCM(ivKey)
	if err != nil {
		t.Fatal(err)
	}
	pt, err := gcm.Open(nil, nonce, ct, []byte(ivOrgA))
	if err == nil {
		t.Fatalf("tampered ciphertext decrypted without error, got plaintext %q", pt)
	}
	if pt != nil {
		t.Fatalf("tampered decrypt returned non-nil plaintext on error: %q", pt)
	}
}

// ── 3. Tenant isolation (AAD) ───────────────────────────────────────────────

func TestDecryptUnderWrongOrgIDRejected(t *testing.T) {
	blob := mustHex(t, ivBlobHex)
	nonce, ct := blob[headerLen:headerLen+nonceLen], blob[headerLen+nonceLen:]
	gcm, err := newGCM(ivKey)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := gcm.Open(nil, nonce, ct, []byte(ivOrgB)); err == nil {
		t.Fatal("decrypt under the wrong org_id (AAD) succeeded; tenant isolation broken")
	}
}

// ── 4. Key-version boundaries ───────────────────────────────────────────────

func TestVersion0AndMaxUint16RoundTrip(t *testing.T) {
	cases := []struct {
		hexBlob string
		want    int
	}{{ivBlobV0Hex, 0}, {ivBlobV65535Hex, 65535}}
	for _, c := range cases {
		blob := mustHex(t, c.hexBlob)
		version := int(blob[1])<<8 | int(blob[2])
		if version != c.want {
			t.Fatalf("version = %d, want %d", version, c.want)
		}
		nonce, ct := blob[headerLen:headerLen+nonceLen], blob[headerLen+nonceLen:]
		gcm, err := newGCM(ivKey)
		if err != nil {
			t.Fatal(err)
		}
		pt, err := gcm.Open(nil, nonce, ct, []byte(ivOrgA))
		if err != nil || string(pt) != ivPT {
			t.Fatalf("round trip failed for version %d: err=%v pt=%q", c.want, err, pt)
		}
	}
}

// TestVersionAboveUint16Rejected documents the asymmetry found during this
// interop pass: crypto.go's Encrypt() explicitly rejects a version above
// math.MaxUint16 with a CryptoError-wrapped error (see crypto.go's own
// comment at the Encrypt definition). crypto.py's encrypt() has NO equivalent
// guard and would instead raise a bare struct.error from a failed
// `struct.Struct(">BH").pack(...)` call — see the Python twin test
// test_version_above_uint16_raises_struct_error_not_crypto_error. Both
// FAIL (neither silently wraps/truncates), but with different error types —
// recorded here, not patched, per this phase's no-production-change
// constraint.
func TestVersionAboveUint16Rejected(t *testing.T) {
	kek, err := NewDevKEKProvider("test-passphrase", []byte("0123456789abcdef-salt"), 1)
	if err != nil {
		t.Fatal(err)
	}
	c := New(kek, time.Minute)
	db := newFakeDB()
	// Seed org_keys directly with an out-of-range version (65536). This can
	// only happen via a fake DB in a test — real org_keys.key_version is a
	// bounded column — but it is exactly the input Encrypt()'s own guard
	// (`version > math.MaxUint16`, see crypto.go) exists to reject, so the
	// test constructs the one condition that guard is for.
	dek := bytes.Repeat([]byte{0x11}, 32)
	wrapped, _, err := kek.Wrap(ivOrgA, dek)
	if err != nil {
		t.Fatal(err)
	}
	db.rows[orgVer{ivOrgA, 65536}] = wrapped

	_, err = c.Encrypt(context.Background(), db, ivOrgA, ivPT)
	if err == nil {
		t.Fatal("expected an error for key_version=65536, got nil")
	}
	if !strings.Contains(err.Error(), "does not fit") {
		t.Fatalf("expected the key-version-overflow error, got: %v", err)
	}
}

// ── 5. DEK wrapping interoperability (Argon2id KEK parity) ──────────────────

func TestArgon2idKEKDerivationMatchesFixedVector(t *testing.T) {
	kek := argon2.IDKey([]byte(ivKEKPassphrase), []byte(ivKEKSalt), kdfTimeCost, kdfMemoryKiB, kdfParallel, kdfKeyLen)
	if hex.EncodeToString(kek) != ivKEKHex {
		t.Fatalf("KEK = %s, want %s (Argon2id parameters or inputs diverged from the Python side)",
			hex.EncodeToString(kek), ivKEKHex)
	}
}

func TestGoUnwrapsAWrappedDEKVector(t *testing.T) {
	kek, err := NewDevKEKProvider(ivKEKPassphrase, []byte(ivKEKSalt), 1)
	if err != nil {
		t.Fatal(err)
	}
	wrapped := mustHex(t, ivWrappedDEKHex)
	dek, err := kek.Unwrap(ivOrgA, wrapped, 1)
	if err != nil {
		t.Fatalf("unwrap failed: %v", err)
	}
	want := bytes.Repeat([]byte{0xff}, 32)
	if !bytes.Equal(dek, want) {
		t.Fatalf("unwrapped DEK = %x, want %x", dek, want)
	}
}

// ── 6. Production randomness regression ─────────────────────────────────────

// TestProductionWrapNonceIsFreshEachCall exercises the ACTUAL production
// KEK-wrap path (DevKEKProvider.Wrap — the method Cryptor.wrap calls for
// every real DEK wrap) twice with the identical (org, dek) input and confirms
// the nonce prefix differs each time, i.e. it is drawn from crypto/rand and
// not memoized/fixed.
func TestProductionWrapNonceIsFreshEachCall(t *testing.T) {
	kek, err := NewDevKEKProvider("prod-path-check-passphrase", []byte("prod-path-check-salt-16b"), 1)
	if err != nil {
		t.Fatal(err)
	}
	dek := bytes.Repeat([]byte{0x42}, 32)
	w1, _, err := kek.Wrap(ivOrgA, dek)
	if err != nil {
		t.Fatal(err)
	}
	w2, _, err := kek.Wrap(ivOrgA, dek)
	if err != nil {
		t.Fatal(err)
	}
	if bytes.Equal(w1[:nonceLen], w2[:nonceLen]) {
		t.Fatal("DevKEKProvider.Wrap produced the same nonce twice")
	}
	if bytes.Equal(w1, w2) {
		t.Fatal("DevKEKProvider.Wrap produced identical wrapped output twice")
	}
	d1, err := kek.Unwrap(ivOrgA, w1, 1)
	if err != nil || !bytes.Equal(d1, dek) {
		t.Fatalf("unwrap(w1) = %x, %v; want %x, nil", d1, err, dek)
	}
	d2, err := kek.Unwrap(ivOrgA, w2, 1)
	if err != nil || !bytes.Equal(d2, dek) {
		t.Fatalf("unwrap(w2) = %x, %v; want %x, nil", d2, err, dek)
	}
}

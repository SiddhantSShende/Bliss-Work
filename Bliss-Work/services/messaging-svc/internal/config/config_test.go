package config

import (
	"strings"
	"testing"
)

// setRequiredEnv sets the env vars Load() demands regardless of TB_ENV, so
// each test below only needs to vary the one thing it's actually testing.
func setRequiredEnv(t *testing.T) {
	t.Helper()
	t.Setenv("MESSAGING_DATABASE_URL", "postgres://user:pass@localhost/db")
	t.Setenv("JWKS_URL", "https://auth.example.test/.well-known/jwks.json")
	t.Setenv("KAFKA_BROKERS", "kafka:9092")
	t.Setenv("MEDIA_URL_SECRET", strings.Repeat("a", 32))
}

// The dev KEK passphrase/salt are public, committed-to-source values (see the
// doc comment in Load()). If TB_ENV=production and either is still in place,
// startup must fail loudly rather than silently encrypting every org's data
// with a key anyone can read in the repo; with real values for both (plus a
// valid KMS config), it must succeed.
func TestLoad_ProductionMasterSecretValidation(t *testing.T) {
	const realPassphrase = "a-real-passphrase-not-the-dev-default"
	const realSalt = "a-real-salt-thats-at-least-16-bytes"
	cases := []struct {
		name             string
		passphrase       string // "" leaves DATA_MASTER_PASSPHRASE unset (the dev default)
		salt             string // "" leaves DATA_MASTER_SALT unset (the dev default)
		wantErrSubstring string // "" means Load() must succeed
	}{
		{name: "dev passphrase is refused", salt: realSalt, wantErrSubstring: "DATA_MASTER_PASSPHRASE"},
		{name: "dev salt is refused", passphrase: realPassphrase, wantErrSubstring: "DATA_MASTER_SALT"},
		{name: "real secrets are accepted", passphrase: realPassphrase, salt: realSalt},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			setRequiredEnv(t)
			t.Setenv("TB_ENV", "production")
			if tc.passphrase != "" {
				t.Setenv("DATA_MASTER_PASSPHRASE", tc.passphrase)
			}
			if tc.salt != "" {
				t.Setenv("DATA_MASTER_SALT", tc.salt)
			}
			if tc.wantErrSubstring == "" {
				setValidKMSEnv(t)
			}

			_, err := Load()
			if tc.wantErrSubstring == "" {
				if err != nil {
					t.Fatalf("Load() = %v; want no error", err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tc.wantErrSubstring) {
				t.Fatalf("Load() = %v; want an error naming %s", err, tc.wantErrSubstring)
			}
		})
	}
}

// setValidKMSEnv sets the kms-provider env vars a fully-valid production
// config needs, on top of setRequiredEnv + real master secrets.
func setValidKMSEnv(t *testing.T) {
	t.Helper()
	t.Setenv("DATA_KEK_PROVIDER", "kms")
	t.Setenv("DATA_KMS_BACKEND", "vault-transit")
	t.Setenv("DATA_KMS_KEY_ID", "taskboard-dek")
	t.Setenv("VAULT_ADDR", "https://vault:8200")
	t.Setenv("VAULT_TOKEN", "s.xxxx")
}

// Outside production the convenient dev defaults must keep working untouched
// — this check only ever fires when TB_ENV is production/prod.
func TestLoad_DevelopmentAllowsDevDefaults(t *testing.T) {
	setRequiredEnv(t)

	if _, err := Load(); err != nil {
		t.Fatalf("Load() with dev defaults and no TB_ENV = %v; want no error", err)
	}
}

// ── DATA_KEK_PROVIDER is opt-in in production: "dev" is an accepted
// provider; "kms" is opt-in and validated strictly when selected; only an
// unrecognized value is rejected outright. ─────────────────────────────────

// DATA_KEK_PROVIDER's full production validation matrix: "dev" is an
// accepted provider, as is leaving it unset (it defaults to "dev" -- see
// config.go:176, the accepted historical default, not a startup failure);
// "kms" is opt-in and validated strictly when selected -- a valid key id +
// HTTPS vault address must pass, a missing key id must be rejected by name
// (confirming the KEK-provider-enforcement check does not bypass the
// existing key-id/vault-address/token validation), and a plaintext (http://)
// vault address must be rejected too, since the DEK and the Vault token both
// cross it in cleartext otherwise -- see KMSKEKProvider.transit in
// internal/crypto/crypto.go, which relies entirely on the URL scheme for
// transport security; only an unrecognized provider value is rejected
// outright.
func TestLoad_ProductionKEKProviderValidation(t *testing.T) {
	cases := []struct {
		name string
		// kekProvider == nil leaves DATA_KEK_PROVIDER unset entirely.
		kekProvider      *string
		kmsKeyID         string // only set when kekProvider names "kms"
		vaultAddr        string // only set when kekProvider names "kms"
		wantErrSubstring string // "" means Load() must succeed
	}{
		{name: "dev KEK provider", kekProvider: strPtr("dev")},
		{name: "unset KEK provider defaults to dev", kekProvider: nil},
		{name: "invalid KEK provider", kekProvider: strPtr("not-a-real-provider"), wantErrSubstring: "DATA_KEK_PROVIDER"},
		{name: "kms provider with valid config", kekProvider: strPtr("kms"), kmsKeyID: "taskboard-dek", vaultAddr: "https://vault:8200"},
		{name: "kms provider missing key id", kekProvider: strPtr("kms"), vaultAddr: "https://vault:8200", wantErrSubstring: "DATA_KMS_KEY_ID"},
		{name: "kms provider with plaintext vault address", kekProvider: strPtr("kms"), kmsKeyID: "taskboard-dek", vaultAddr: "http://vault:8200", wantErrSubstring: "https://"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			setRequiredEnv(t)
			t.Setenv("TB_ENV", "production")
			t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
			t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
			if tc.kekProvider != nil {
				t.Setenv("DATA_KEK_PROVIDER", *tc.kekProvider)
			}
			if tc.kekProvider != nil && *tc.kekProvider == "kms" {
				t.Setenv("DATA_KMS_BACKEND", "vault-transit")
				if tc.kmsKeyID != "" {
					t.Setenv("DATA_KMS_KEY_ID", tc.kmsKeyID)
				}
				t.Setenv("VAULT_ADDR", tc.vaultAddr)
				t.Setenv("VAULT_TOKEN", "s.xxxx")
			}

			_, err := Load()
			if tc.wantErrSubstring == "" {
				if err != nil {
					t.Fatalf("Load() = %v; want no error", err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tc.wantErrSubstring) {
				t.Fatalf("Load() = %v; want an error naming %s", err, tc.wantErrSubstring)
			}
		})
	}
}

func strPtr(s string) *string { return &s }

// Non-production behavior must remain exactly as it was: the dev KEK
// provider is still allowed outside production.
func TestLoad_DevelopmentStillAllowsDevKEKProvider(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("DATA_KEK_PROVIDER", "dev")

	if _, err := Load(); err != nil {
		t.Fatalf("Load() with dev KEK provider outside production = %v; want no error", err)
	}
}

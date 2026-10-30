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
// doc comment in Load()). If TB_ENV=production and they're still in place,
// startup must fail loudly rather than silently encrypting every org's data
// with a key anyone can read in the repo.
func TestLoad_ProductionRefusesDevMasterPassphrase(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")

	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "DATA_MASTER_PASSPHRASE") {
		t.Fatalf("Load() with dev passphrase in production = %v; want an error naming DATA_MASTER_PASSPHRASE", err)
	}
}

func TestLoad_ProductionRefusesDevMasterSalt(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")

	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "DATA_MASTER_SALT") {
		t.Fatalf("Load() with dev salt in production = %v; want an error naming DATA_MASTER_SALT", err)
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

func TestLoad_ProductionAcceptsRealSecrets(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
	setValidKMSEnv(t)

	if _, err := Load(); err != nil {
		t.Fatalf("Load() with real secrets in production = %v; want no error", err)
	}
}

// Outside production the convenient dev defaults must keep working untouched
// — this check only ever fires when TB_ENV is production/prod.
func TestLoad_DevelopmentAllowsDevDefaults(t *testing.T) {
	setRequiredEnv(t)

	if _, err := Load(); err != nil {
		t.Fatalf("Load() with dev defaults and no TB_ENV = %v; want no error", err)
	}
}

// ── Phase 3C: DATA_KEK_PROVIDER must be kms in production ──────────────────

// TestLoad_ProductionRejectsDevKEKProvider -- NOT YET EXECUTED, see the
// package-level note in crypto_interop_vectors_test.go: no Go toolchain is
// available in this environment. Written to mirror the Python services'
// identical test (test_prod_rejects_dev_provider) and manually cross-checked
// against the live config.go source, but must be run with `go test ./...`
// before being trusted.
func TestLoad_ProductionRejectsDevKEKProvider(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
	t.Setenv("DATA_KEK_PROVIDER", "dev")

	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "DATA_KEK_PROVIDER") {
		t.Fatalf("Load() with dev KEK provider in production = %v; want an error naming DATA_KEK_PROVIDER", err)
	}
}

// TestLoad_ProductionRejectsMissingKEKProvider -- NOT YET EXECUTED (see
// above). DATA_KEK_PROVIDER unset defaults to "dev" (config.go:176) -- the
// exact misconfiguration this check exists to catch (real secrets + Vault
// vars present, but the provider switch itself forgotten).
func TestLoad_ProductionRejectsMissingKEKProvider(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
	// DATA_KEK_PROVIDER deliberately left unset -- defaults to "dev".
	t.Setenv("VAULT_ADDR", "https://vault:8200")
	t.Setenv("VAULT_TOKEN", "s.xxxx")

	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "DATA_KEK_PROVIDER") {
		t.Fatalf("Load() with unset DATA_KEK_PROVIDER in production = %v; want an error naming DATA_KEK_PROVIDER", err)
	}
}

// TestLoad_ProductionAcceptsKMSProviderWithValidConfig -- NOT YET EXECUTED
// (see above). kms + valid key-id/vault fields must still pass.
func TestLoad_ProductionAcceptsKMSProviderWithValidConfig(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
	setValidKMSEnv(t)

	if _, err := Load(); err != nil {
		t.Fatalf("Load() with kms provider + valid config in production = %v; want no error", err)
	}
}

// TestLoad_ProductionKMSStillRejectsMissingKeyID -- NOT YET EXECUTED (see
// above). Confirms the new provider-enforcement check does not bypass the
// existing (newly added alongside it, since none existed in Go before this
// change -- see this task's report) key-id/vault-address/token validation.
func TestLoad_ProductionKMSStillRejectsMissingKeyID(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
	t.Setenv("DATA_KEK_PROVIDER", "kms")
	t.Setenv("DATA_KMS_BACKEND", "vault-transit")
	// DATA_KMS_KEY_ID deliberately left unset.
	t.Setenv("VAULT_ADDR", "https://vault:8200")
	t.Setenv("VAULT_TOKEN", "s.xxxx")

	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "DATA_KMS_KEY_ID") {
		t.Fatalf("Load() with kms provider and no key id in production = %v; want an error naming DATA_KMS_KEY_ID", err)
	}
}

// TestLoad_DevelopmentStillAllowsDevKEKProvider -- NOT YET EXECUTED (see
// above). Non-production behavior must remain exactly as it was.
func TestLoad_DevelopmentStillAllowsDevKEKProvider(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("DATA_KEK_PROVIDER", "dev")

	if _, err := Load(); err != nil {
		t.Fatalf("Load() with dev KEK provider outside production = %v; want no error", err)
	}
}

// TestLoad_ProductionRejectsPlaintextVaultAddr -- NOT YET EXECUTED (see above,
// no Go toolchain available in this environment). The DEK and the Vault token
// both cross VaultAddr in cleartext over plain HTTP -- see KMSKEKProvider.transit
// in internal/crypto/crypto.go, which uses an *http.Client with no TLS
// configuration of its own and therefore relies entirely on the URL scheme.
func TestLoad_ProductionRejectsPlaintextVaultAddr(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("TB_ENV", "production")
	t.Setenv("DATA_MASTER_PASSPHRASE", "a-real-passphrase-not-the-dev-default")
	t.Setenv("DATA_MASTER_SALT", "a-real-salt-thats-at-least-16-bytes")
	t.Setenv("DATA_KEK_PROVIDER", "kms")
	t.Setenv("DATA_KMS_BACKEND", "vault-transit")
	t.Setenv("DATA_KMS_KEY_ID", "taskboard-dek")
	t.Setenv("VAULT_ADDR", "http://vault:8200")
	t.Setenv("VAULT_TOKEN", "s.xxxx")

	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "https://") {
		t.Fatalf("Load() with plaintext VAULT_ADDR in production = %v; want an error requiring https://", err)
	}
}

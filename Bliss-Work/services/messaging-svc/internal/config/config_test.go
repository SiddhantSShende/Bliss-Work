package config

import (
	"strings"
	"testing"
	"time"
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

func TestPresenceReconciliationDefaultMatchesRustAndKillSwitchDisables(t *testing.T) {
	setRequiredEnv(t)
	t.Setenv("CALL_PRESENCE_RECONCILE", "")
	cfg, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if !cfg.CallPresenceReconcile {
		t.Fatal("presence reconciliation default must match the Rust service")
	}

	t.Setenv("CALL_PRESENCE_RECONCILE", "false")
	cfg, err = Load()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.CallPresenceReconcile {
		t.Fatal("CALL_PRESENCE_RECONCILE=false did not disable reconciliation")
	}

	t.Setenv("CALL_PRESENCE_RECONCILE", "true")
	cfg, err = Load()
	if err != nil {
		t.Fatal(err)
	}
	if !cfg.CallPresenceReconcile {
		t.Fatal("CALL_PRESENCE_RECONCILE=true did not enable reconciliation")
	}
}

func TestExtMailIsOffByDefaultAndGuardedInProduction(t *testing.T) {
	c := loadExtMail()
	if c.Enabled || c.AllowPrivateHosts || !c.Workers {
		t.Fatalf("defaults: %+v", c)
	}
	if len(c.FreeProviders) != 1 || c.FreeProviders[0] != "microsoft" || c.RetentionDays != 90 {
		t.Fatalf("defaults: %+v", c)
	}
	base := ExtMailConfig{Enabled: true, ClamAVAddr: "clamav:3310", OAuthRedirectBase: "https://app.example/cb", WebBase: "https://app.example", AuthURL: "http://auth-svc:8001", AuthToken: "t"}
	ok := &Config{ExtMail: base}
	if err := ok.validateExtMail(true); err != nil {
		t.Fatalf("valid production config rejected: %v", err)
	}
	for name, mut := range map[string]func(*ExtMailConfig){
		"http redirect":   func(e *ExtMailConfig) { e.OAuthRedirectBase = "http://app.example/cb" },
		"private hosts":   func(e *ExtMailConfig) { e.AllowPrivateHosts = true },
		"no scanner":      func(e *ExtMailConfig) { e.ClamAVAddr = "" },
		"no web base":     func(e *ExtMailConfig) { e.WebBase = "" },
		"no auth url":     func(e *ExtMailConfig) { e.AuthURL = "" },
		"no auth token":   func(e *ExtMailConfig) { e.AuthToken = "" },
		"half google app": func(e *ExtMailConfig) { e.GoogleClientID = "x" },
		"half ms app":     func(e *ExtMailConfig) { e.MicrosoftClientSecret = "x" },
	} {
		e := base
		mut(&e)
		if err := (&Config{ExtMail: e}).validateExtMail(true); err == nil {
			t.Errorf("%s: production config accepted", name)
		}
	}
	// Disabled means nothing is validated: the feature does not exist.
	if err := (&Config{ExtMail: ExtMailConfig{AllowPrivateHosts: true}}).validateExtMail(true); err != nil {
		t.Fatalf("disabled feature must not be validated: %v", err)
	}
	// Dev may skip the scanner and use http, but still not half-configured apps.
	if err := (&Config{ExtMail: ExtMailConfig{Enabled: true}}).validateExtMail(false); err != nil {
		t.Fatalf("dev config rejected: %v", err)
	}
}

// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2: External Mail is temporarily disabled. With EXTMAIL_ENABLED unset or
// false, a production process must start with NO Google/Microsoft OAuth credentials, no ClamAV address and no auth-svc
// settings: nothing about the feature may be required, validated or read into a running component.
func TestExtMailDeferredDisabledNeedsNoOAuthCredentialsInProduction(t *testing.T) {
	for _, k := range []string{"EXTMAIL_GOOGLE_CLIENT_ID", "EXTMAIL_GOOGLE_CLIENT_SECRET", "EXTMAIL_MICROSOFT_CLIENT_ID", "EXTMAIL_MICROSOFT_CLIENT_SECRET", "EXTMAIL_CLAMAV_ADDR", "EXTMAIL_AUTH_URL", "EXTMAIL_AUTH_INTERNAL_TOKEN"} {
		t.Setenv(k, "")
	}
	for _, set := range []bool{false, true} {
		if set {
			t.Setenv("EXTMAIL_ENABLED", "false")
		} else {
			t.Setenv("EXTMAIL_ENABLED", "")
		}
		c := loadExtMail()
		if c.Enabled {
			t.Fatalf("external mail must be off (set=%v): %+v", set, c)
		}
		if c.GoogleClientID != "" || c.GoogleClientSecret != "" || c.MicrosoftClientID != "" || c.MicrosoftClientSecret != "" {
			t.Fatalf("no OAuth credentials are configured in this scenario: %+v", c)
		}
		if err := (&Config{ExtMail: c}).validateExtMail(true); err != nil {
			t.Fatalf("a disabled external mail must not block production startup (set=%v): %v", set, err)
		}
	}
}

// The loader must actually READ every EXTMAIL_* setting. The test above builds
// ExtMailConfig by hand, which is how a field that no code ever assigned (and so
// silently stayed zero = "unlimited" / "not configured") went unnoticed.
func TestLoadExtMailReadsEveryEntitlementAndQuotaSetting(t *testing.T) {
	// Defaults: quotas are ON, not zero.
	d := loadExtMail()
	if d.OrgMaxBytes != 20<<30 || d.AccountMaxBytes != 5<<30 || d.OrgStagedMaxBytes != 512<<20 ||
		d.SendAttachmentsMax != 18<<20 || d.SendPerDay != 500 || d.MaxRetentionDays != 365 {
		t.Fatalf("default quotas not applied: %+v", d)
	}
	if d.EntitlementEvery != 300*time.Second || d.EntitlementWatch != 30*time.Second || d.EntitlementMaxAge != 24*time.Hour {
		t.Fatalf("default entitlement timings not applied: %+v", d)
	}
	if d.AuthURL != "" || d.AuthToken != "" {
		t.Fatalf("auth-svc must be unset unless configured: %+v", d)
	}

	t.Setenv("EXTMAIL_AUTH_URL", " http://auth-svc:8001/ ")
	t.Setenv("EXTMAIL_AUTH_INTERNAL_TOKEN", "tok")
	t.Setenv("EXTMAIL_ENTITLEMENT_INTERVAL_SECONDS", "120")
	t.Setenv("EXTMAIL_ENTITLEMENT_WATCH_SECONDS", "10")
	t.Setenv("EXTMAIL_ENTITLEMENT_MAX_AGE_SECONDS", "3600")
	t.Setenv("EXTMAIL_ORG_MAX_BYTES", "1000")
	t.Setenv("EXTMAIL_ACCOUNT_MAX_BYTES", "500")
	t.Setenv("EXTMAIL_MAX_RETENTION_DAYS", "30")
	t.Setenv("EXTMAIL_ORG_STAGED_MAX_BYTES", "2000")
	t.Setenv("EXTMAIL_SEND_ATTACHMENTS_MAX_BYTES", "3000")
	t.Setenv("EXTMAIL_SEND_PER_DAY", "7")
	c := loadExtMail()
	if c.AuthURL != "http://auth-svc:8001" || c.AuthToken != "tok" {
		t.Fatalf("auth-svc settings not read: %q %q", c.AuthURL, c.AuthToken)
	}
	if c.EntitlementEvery != 120*time.Second || c.EntitlementWatch != 10*time.Second || c.EntitlementMaxAge != time.Hour {
		t.Fatalf("entitlement timings not read: %+v", c)
	}
	if c.OrgMaxBytes != 1000 || c.AccountMaxBytes != 500 || c.MaxRetentionDays != 30 ||
		c.OrgStagedMaxBytes != 2000 || c.SendAttachmentsMax != 3000 || c.SendPerDay != 7 {
		t.Fatalf("quota settings not read: %+v", c)
	}

	// A zero/negative value must not switch a quota off.
	t.Setenv("EXTMAIL_ORG_MAX_BYTES", "0")
	t.Setenv("EXTMAIL_SEND_PER_DAY", "-5")
	z := loadExtMail()
	if z.OrgMaxBytes < 1 || z.SendPerDay < 1 {
		t.Fatalf("a zeroed variable disabled a quota: %+v", z)
	}

	// End to end: production validation passes from the environment alone.
	t.Setenv("EXTMAIL_ENABLED", "true")
	t.Setenv("EXTMAIL_CLAMAV_ADDR", "clamav:3310")
	t.Setenv("EXTMAIL_OAUTH_REDIRECT_BASE", "https://app.example/cb")
	t.Setenv("EXTMAIL_WEB_BASE", "https://app.example")
	if err := (&Config{ExtMail: loadExtMail()}).validateExtMail(true); err != nil {
		t.Fatalf("a fully configured production environment was refused: %v", err)
	}
	t.Setenv("EXTMAIL_AUTH_URL", "")
	if err := (&Config{ExtMail: loadExtMail()}).validateExtMail(true); err == nil {
		t.Fatal("production without EXTMAIL_AUTH_URL must be refused")
	}
}

func TestExtMailFreeProvidersNone(t *testing.T) {
	t.Setenv("EXTMAIL_FREE_PROVIDERS", "none")
	got := loadExtMail().FreeProviders
	if got == nil || len(got) != 0 {
		t.Fatalf("none must be a non-nil empty list (nil means the microsoft default), got %#v", got)
	}
	t.Setenv("EXTMAIL_FREE_PROVIDERS", "")
	if got := loadExtMail().FreeProviders; len(got) != 1 || got[0] != "microsoft" {
		t.Fatalf("unset keeps the default, got %#v", got)
	}
	t.Setenv("EXTMAIL_FREE_PROVIDERS", "Microsoft, gmail")
	if got := loadExtMail().FreeProviders; len(got) != 2 {
		t.Fatalf("list parsing unchanged, got %#v", got)
	}
}

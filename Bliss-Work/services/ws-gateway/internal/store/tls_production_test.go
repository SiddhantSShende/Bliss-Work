package store

// REDIS_TLS_SKIP_VERIFY must never take effect when TB_ENV names a production
// environment. New() never dials Redis (redis.NewClient only connects on first
// use), so these tests need no live server: a rediss:// URL is enough to reach
// the TLS branch in New(), and the assertions are entirely about whether New()
// itself accepts or refuses the combination of env vars.

import (
	"os"
	"testing"
)

func withEnv(t *testing.T, key, value string) {
	t.Helper()
	had, existed := os.LookupEnv(key)
	if value == "" {
		os.Unsetenv(key)
	} else {
		os.Setenv(key, value)
	}
	t.Cleanup(func() {
		if existed {
			os.Setenv(key, had)
		} else {
			os.Unsetenv(key)
		}
	})
}

func TestNew_RefusesInsecureSkipVerifyInProduction(t *testing.T) {
	for _, tbEnv := range []string{"production", "prod", "PRODUCTION", " Prod "} {
		t.Run(tbEnv, func(t *testing.T) {
			withEnv(t, "TB_ENV", tbEnv)
			withEnv(t, "REDIS_TLS_SKIP_VERIFY", "1")

			_, err := New("rediss://127.0.0.1:16379/0")
			if err == nil {
				t.Fatalf("New() with TB_ENV=%q and REDIS_TLS_SKIP_VERIFY=1 must return an error, got nil", tbEnv)
			}
		})
	}
}

func TestNew_AllowsInsecureSkipVerifyOutsideProduction(t *testing.T) {
	for _, tbEnv := range []string{"", "development", "staging", "test"} {
		t.Run("tb_env="+tbEnv, func(t *testing.T) {
			withEnv(t, "TB_ENV", tbEnv)
			withEnv(t, "REDIS_TLS_SKIP_VERIFY", "1")

			st, err := New("rediss://127.0.0.1:16379/0")
			if err != nil {
				t.Fatalf("New() with TB_ENV=%q and REDIS_TLS_SKIP_VERIFY=1 must still succeed (existing dev behaviour), got error: %v", tbEnv, err)
			}
			if st == nil {
				t.Fatal("New() returned nil Store with nil error")
			}
			_ = st.Close()
		})
	}
}

func TestNew_ProductionWithoutSkipVerifyStillWorks(t *testing.T) {
	// Guards against the new check being too aggressive: production is fine
	// as long as REDIS_TLS_SKIP_VERIFY is not set to "1".
	withEnv(t, "TB_ENV", "production")
	withEnv(t, "REDIS_TLS_SKIP_VERIFY", "")

	st, err := New("rediss://127.0.0.1:16379/0")
	if err != nil {
		t.Fatalf("New() in production without REDIS_TLS_SKIP_VERIFY must succeed, got error: %v", err)
	}
	if st == nil {
		t.Fatal("New() returned nil Store with nil error")
	}
	_ = st.Close()
}

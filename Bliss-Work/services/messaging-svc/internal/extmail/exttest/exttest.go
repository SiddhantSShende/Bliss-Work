// Package exttest opens the opt-in scratch database for external-mail
// integration tests. Same contract as store's own DB tests: set
// MESSAGING_TEST_DATABASE_URL to a NON-superuser role, because a superuser
// bypasses row-level security and every isolation test would pass vacuously.
package exttest

import (
	"context"
	"os"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/internal/store"
)

// OpenStore connects, refuses a privileged role, and applies every migration through
// the production ledger (Store.Migrate), so calling it repeatedly is safe.
func OpenStore(t testing.TB) *store.Store {
	t.Helper()
	url := os.Getenv("MESSAGING_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("MESSAGING_TEST_DATABASE_URL not set")
	}
	ctx := context.Background()
	kek, err := crypto.NewDevKEKProvider("exttest-passphrase", []byte("0123456789abcdef"), 1)
	if err != nil {
		t.Fatal(err)
	}
	s, err := store.New(ctx, url, crypto.New(kek, time.Minute))
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	t.Cleanup(s.Close)

	var privileged bool
	if err := s.Pool().QueryRow(ctx, `SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = current_user`).Scan(&privileged); err != nil {
		t.Fatal(err)
	}
	if privileged {
		t.Fatal("MESSAGING_TEST_DATABASE_URL connects as a SUPERUSER/BYPASSRLS role; RLS would not apply, so isolation tests would prove nothing")
	}

	// Apply the migrations through the PRODUCTION path (ledger + checksums + advisory lock), not by replaying every file raw.
	// Replaying is not safe: migrations such as 0049 deliberately omit IF NOT EXISTS (schema drift must fail), so the second
	// OpenStore against the same database failed with "column already exists" and took every later extmail test with it.
	// Migrate is idempotent through schema_migrations and safe when several test binaries share a database.
	if err := s.Migrate(ctx); err != nil {
		t.Fatalf("migrate: %v", err)
	}
	return s
}

// ParkOtherAccounts pushes every existing account's next sync a day out, so a
// worker under test claims only the accounts the test creates afterwards.
func ParkOtherAccounts(t testing.TB, s *store.Store) {
	t.Helper()
	ctx := context.Background()
	tx, err := s.Pool().Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx)
	if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`); err != nil {
		t.Fatal(err)
	}
	if _, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET next_sync_at = now() + interval '1 day'`); err != nil {
		t.Fatal(err)
	}
	if err := tx.Commit(ctx); err != nil {
		t.Fatal(err)
	}
}

// MakeDue makes one account immediately due and clears any lease.
func MakeDue(t testing.TB, s *store.Store, accountID string) {
	t.Helper()
	ctx := context.Background()
	tx, err := s.Pool().Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	if _, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET next_sync_at = now() - interval '1 second', lease_until = NULL, lease_owner = NULL WHERE id = $1`, accountID); err != nil {
		t.Fatal(err)
	}
	if err := tx.Commit(ctx); err != nil {
		t.Fatal(err)
	}
}

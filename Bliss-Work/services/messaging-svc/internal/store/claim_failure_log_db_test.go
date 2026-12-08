package store

// Failure injection for the two claim paths that used to drop errors silently (`_ = s.Finish...`):
// ClaimExtAccounts and ClaimExtOutgoing, when a claimed row cannot be decrypted. Real Postgres with RLS
// (see lifecycleStore). The parking write is made to fail with a scratch trigger whose message carries a
// sentinel, so the tests also prove no database text reaches the log.

import (
	"bytes"
	"context"
	"encoding/json"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

type lockedBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (l *lockedBuf) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.Write(p)
}
func (l *lockedBuf) records(t *testing.T) []map[string]any {
	t.Helper()
	l.mu.Lock()
	defer l.mu.Unlock()
	var out []map[string]any
	for _, line := range strings.Split(strings.TrimSpace(l.b.String()), "\n") {
		if line == "" {
			continue
		}
		m := map[string]any{}
		if err := json.Unmarshal([]byte(line), &m); err != nil {
			t.Fatalf("log line is not JSON: %q", line)
		}
		out = append(out, m)
	}
	return out
}
func (l *lockedBuf) raw() string { l.mu.Lock(); defer l.mu.Unlock(); return l.b.String() }

func captureDefaultLog(t *testing.T) *lockedBuf {
	t.Helper()
	buf := &lockedBuf{}
	prev := slog.Default()
	slog.SetDefault(slog.New(slog.NewJSONHandler(buf, &slog.HandlerOptions{Level: slog.LevelDebug})))
	t.Cleanup(func() { slog.SetDefault(prev) })
	return buf
}

const remoteSentinel = "SENTINEL-DB-TEXT-7731"

func mustExecBypass(t *testing.T, s *Store, sql string, args ...any) {
	t.Helper()
	ctx := context.Background()
	if err := s.withBypass(ctx, func(tx pgx.Tx) error { _, e := tx.Exec(ctx, sql, args...); return e }); err != nil {
		t.Fatalf("setup sql failed: %v", err)
	}
}

// blockParking makes the UPDATE that parks a row as failed/error raise an error whose text is the sentinel.
func blockParking(t *testing.T, s *Store, table, fn, when string) {
	t.Helper()
	mustExecBypass(t, s, `CREATE OR REPLACE FUNCTION `+fn+`() RETURNS trigger LANGUAGE plpgsql AS $$
		BEGIN RAISE EXCEPTION '`+remoteSentinel+`'; END $$`)
	mustExecBypass(t, s, `CREATE TRIGGER `+fn+`_t BEFORE UPDATE ON `+table+` FOR EACH ROW WHEN (`+when+`) EXECUTE FUNCTION `+fn+`()`)
	t.Cleanup(func() {
		mustExecBypass(t, s, `DROP TRIGGER IF EXISTS `+fn+`_t ON `+table)
		mustExecBypass(t, s, `DROP FUNCTION IF EXISTS `+fn+`()`)
	})
}

func onlyWarnings(recs []map[string]any, msgPart string) []map[string]any {
	var out []map[string]any
	for _, r := range recs {
		if m, _ := r["msg"].(string); strings.Contains(m, msgPart) && r["level"] == "WARN" {
			out = append(out, r)
		}
	}
	return out
}

func assertNoSensitiveText(t *testing.T, logText string, secrets ...string) {
	t.Helper()
	for _, s := range append(secrets, remoteSentinel, "hunter2-very-secret", "crypto error", "ciphertext", "decrypt failed", "ERROR:", "SQLSTATE") {
		if strings.Contains(logText, s) {
			t.Errorf("log leaks %q:\n%s", s, logText)
		}
	}
}

func TestClaimExtAccounts_DecryptFailureIsLoggedAndParkedWithoutExposingText(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	mustExecBypass(t, s, `UPDATE ext_mail_accounts SET next_sync_at = now() + interval '1 day'`)
	org := newID()
	a, err := s.CreateExtAccount(ctx, extAcctInput(org, newID(), "corrupt"+newID()[:8]+"@example.com"))
	if err != nil {
		t.Fatal(err)
	}
	mustExecBypass(t, s, `UPDATE ext_mail_accounts SET secret_enc = '\x00ff00ff'::bytea, next_sync_at = now() - interval '1 minute' WHERE id = $1`, a.ID)
	logs := captureDefaultLog(t)

	got, err := s.ClaimExtAccounts(ctx, "w1", 5, time.Minute, allProviders)
	if err != nil {
		t.Fatalf("claim must not fail because one row cannot be decrypted: %v", err)
	}
	if len(got) != 0 {
		t.Fatalf("an undecryptable account must not be handed to a worker: %+v", got)
	}
	var status, detail string
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT status, coalesce(status_detail,'') FROM ext_mail_accounts WHERE id=$1`, a.ID).Scan(&status, &detail)
	}); err != nil {
		t.Fatal(err)
	}
	if status != "error" || detail != "decrypt_failed" {
		t.Fatalf("account must be parked as error/decrypt_failed, got %s/%s", status, detail)
	}
	w := onlyWarnings(logs.records(t), "could not be decrypted and was parked")
	if len(w) != 1 || w[0]["id"] != a.ID || w[0]["org_id"] != org || w[0]["decrypt_error_class"] != "crypto" {
		t.Fatalf("want exactly one parked warning naming the row and class, got: %s", logs.raw())
	}
	assertNoSensitiveText(t, logs.raw(), a.Email)
}

func TestClaimExtAccounts_ParkingFailureIsLoggedNotSwallowedAndRowIsNotReturned(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	mustExecBypass(t, s, `UPDATE ext_mail_accounts SET next_sync_at = now() + interval '1 day'`)
	org := newID()
	a, err := s.CreateExtAccount(ctx, extAcctInput(org, newID(), "park"+newID()[:8]+"@example.com"))
	if err != nil {
		t.Fatal(err)
	}
	mustExecBypass(t, s, `UPDATE ext_mail_accounts SET secret_enc = '\x00ff00ff'::bytea, next_sync_at = now() - interval '1 minute' WHERE id = $1`, a.ID)
	blockParking(t, s, "ext_mail_accounts", "claimlog_block_acct", `NEW.status = 'error'`)
	logs := captureDefaultLog(t)

	got, err := s.ClaimExtAccounts(ctx, "w1", 5, time.Minute, allProviders)
	if err != nil || len(got) != 0 {
		t.Fatalf("a failed park must neither fail the claim nor return the row: got=%d err=%v", len(got), err)
	}
	w := onlyWarnings(logs.records(t), "could not be parked")
	if len(w) != 1 || w[0]["id"] != a.ID || w[0]["decrypt_error_class"] != "crypto" || w[0]["park_error_class"] != "database" {
		t.Fatalf("want one could-not-be-parked warning with classes crypto/database, got: %s", logs.raw())
	}
	assertNoSensitiveText(t, logs.raw(), a.Email)
}

func queueCorruptOutgoing(t *testing.T, s *Store, org string) (acctID, outID string) {
	t.Helper()
	ctx := context.Background()
	uid := newID()
	a, err := s.CreateExtAccount(ctx, extAcctInput(org, uid, "out"+newID()[:8]+"@example.com"))
	if err != nil {
		t.Fatal(err)
	}
	mustExecBypass(t, s, `UPDATE ext_mail_outgoing SET next_attempt_at = now() + interval '1 day'`)
	id, _, err := s.EnqueueExtOutgoing(ctx, EnqueueExtOutgoingInput{
		OrgID: org, UserID: uid, AccountID: a.ID, MailFrom: a.Email, Rcpts: []string{"x@example.com"},
		Raw: []byte("Subject: hunter2-very-secret\r\n\r\nbody"), IdempotencyKey: newID(), MessageID: "<" + newID() + "@example.com>",
	})
	if err != nil {
		t.Fatal(err)
	}
	mustExecBypass(t, s, `UPDATE ext_mail_outgoing SET raw_enc = '\x00ff00ff'::bytea WHERE id = $1`, id)
	return a.ID, id
}

func TestClaimExtOutgoing_DecryptFailureIsLoggedAndMessageFailedWithoutExposingText(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	_, id := queueCorruptOutgoing(t, s, org)
	logs := captureDefaultLog(t)

	got, err := s.ClaimExtOutgoing(ctx, 5, time.Minute)
	if err != nil || len(got) != 0 {
		t.Fatalf("an undecryptable message must not be handed to the sender: got=%d err=%v", len(got), err)
	}
	var status, code string
	if err := s.withBypass(ctx, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT status, coalesce(last_error,'') FROM ext_mail_outgoing WHERE id=$1`, id).Scan(&status, &code)
	}); err != nil {
		t.Fatal(err)
	}
	if status != "failed" || code != "decrypt_failed" {
		t.Fatalf("message must be failed/decrypt_failed, got %s/%s", status, code)
	}
	w := onlyWarnings(logs.records(t), "could not be decrypted and was parked")
	if len(w) != 1 || w[0]["id"] != id || w[0]["org_id"] != org || w[0]["what"] != "ext_mail_outgoing" || w[0]["decrypt_error_class"] != "crypto" {
		t.Fatalf("want one parked warning naming the row and class, got: %s", logs.raw())
	}
	assertNoSensitiveText(t, logs.raw(), "x@example.com")
}

func TestClaimExtOutgoing_ParkingFailureIsLoggedNotSwallowedAndMessageIsNotSent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	org := newID()
	_, id := queueCorruptOutgoing(t, s, org)
	blockParking(t, s, "ext_mail_outgoing", "claimlog_block_out", `NEW.status = 'failed'`)
	logs := captureDefaultLog(t)

	got, err := s.ClaimExtOutgoing(ctx, 5, time.Minute)
	if err != nil || len(got) != 0 {
		t.Fatalf("a failed park must neither fail the claim nor hand the message to the sender: got=%d err=%v", len(got), err)
	}
	w := onlyWarnings(logs.records(t), "could not be parked")
	if len(w) != 1 || w[0]["id"] != id || w[0]["decrypt_error_class"] != "crypto" || w[0]["park_error_class"] != "database" {
		t.Fatalf("want one could-not-be-parked warning with classes crypto/database, got: %s", logs.raw())
	}
	assertNoSensitiveText(t, logs.raw(), "x@example.com")
}

func TestErrClass_NeverReturnsErrorText(t *testing.T) {
	for err, want := range map[error]string{
		nil:                                 "none",
		ErrExtLeaseLost:                     "lease_lost",
		context.Canceled:                    "context",
		pgx.ErrNoRows:                       "no_rows",
		errString("boom " + remoteSentinel): "other",
	} {
		if got := errClass(err); got != want || strings.Contains(got, remoteSentinel) {
			t.Errorf("errClass(%v)=%q want %q", err, got, want)
		}
	}
}

type errString string

func (e errString) Error() string { return string(e) }

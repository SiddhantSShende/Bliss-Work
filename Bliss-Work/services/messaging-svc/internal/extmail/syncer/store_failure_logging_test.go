package syncer

// Failure injection for the two syncer log sites that used to drop a store error silently:
//
//	folder.go  flush()        ExtendExtLease   -> Warn  "lease extend failed"
//	account.go SyncAccount()  SetExtFolderState -> Error "folder state write failed"
//
// Each test makes exactly ONE real UPDATE fail inside the real Postgres, using a one-shot trigger that exists only in the
// scratch test database (no production seam), and proves three things:
//
//  1. the expected failure IS logged, with the identifiers an operator needs (account, folder) and the database error;
//  2. nothing the REMOTE side controls reaches the log: the mailbox is seeded with a unique marker in the Message-ID header
//     and the Subject, and for the folder-state test the injected database error itself embeds the Message-ID (the way a
//     Postgres "Failing row contains (...)" detail would), so a log line that carried the sync error's text would be caught;
//  3. control flow is unchanged: the pass returns exactly what the same pass returns when the write succeeds.
//
// Opt-in on MESSAGING_TEST_DATABASE_URL like the rest of this package (see worker_test.go).

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/store"
)

// syncLog is a concurrency-safe slog sink that can be read back as structured records.
type syncLog struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (l *syncLog) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.buf.Write(p)
}

func (l *syncLog) raw() string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.buf.String()
}

func (l *syncLog) records(t *testing.T) []map[string]any {
	t.Helper()
	var out []map[string]any
	for _, line := range strings.Split(strings.TrimSpace(l.raw()), "\n") {
		if line == "" {
			continue
		}
		var m map[string]any
		if err := json.Unmarshal([]byte(line), &m); err != nil {
			t.Fatalf("log line is not JSON: %q: %v", line, err)
		}
		out = append(out, m)
	}
	return out
}

func (l *syncLog) byMsg(t *testing.T, msg string) []map[string]any {
	var out []map[string]any
	for _, r := range l.records(t) {
		if r["msg"] == msg {
			out = append(out, r)
		}
	}
	return out
}

func captured() (*syncLog, func(*Config)) {
	l := &syncLog{}
	return l, func(c *Config) {
		c.Logger = slog.New(slog.NewJSONHandler(l, &slog.HandlerOptions{Level: slog.LevelDebug}))
	}
}

// execAsOwner runs DDL/DML on the scratch database under the bypass the harness uses elsewhere.
func (e *env) execAsOwner(t *testing.T, sql string) {
	t.Helper()
	ctx := context.Background()
	tx, err := e.st.Pool().Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx)
	if _, err := tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`); err != nil {
		t.Fatal(err)
	}
	if _, err := tx.Exec(ctx, sql); err != nil {
		t.Fatalf("inject %q: %v", firstLine(sql), err)
	}
	if err := tx.Commit(ctx); err != nil {
		t.Fatal(err)
	}
}

func firstLine(s string) string { return strings.SplitN(strings.TrimSpace(s), "\n", 2)[0] }

// failOnce installs a BEFORE trigger on table that raises with `raise` (the argument list of RAISE EXCEPTION) the FIRST time the WHEN condition
// holds for this test's account, and lets every later matching statement through. A sequence is used as the one-shot
// switch because it is not rolled back with the failing statement. oneShot=false fails every match.
func (e *env) failOnce(t *testing.T, name, table, event, when, raise string, oneShot bool) {
	t.Helper()
	id := strings.ReplaceAll(e.acct.ID, "-", "")[:12]
	fn, trg, seq := fmt.Sprintf("inj_%s_%s_fn", name, id), fmt.Sprintf("inj_%s_%s_trg", name, id), fmt.Sprintf("inj_%s_%s_seq", name, id)
	gate := "TRUE"
	if oneShot {
		gate = fmt.Sprintf("nextval('%s') = 1", seq)
	}
	e.execAsOwner(t, fmt.Sprintf(`
		CREATE SEQUENCE %[3]s;
		CREATE FUNCTION %[1]s() RETURNS trigger LANGUAGE plpgsql AS $f$
		BEGIN
			IF %[6]s THEN RAISE EXCEPTION %[5]s; END IF;
			RETURN NEW;
		END $f$;
		CREATE TRIGGER %[2]s BEFORE %[7]s ON %[4]s FOR EACH ROW WHEN (%[8]s) EXECUTE FUNCTION %[1]s();`,
		fn, trg, seq, table, raise, gate, event, when))
	t.Cleanup(func() {
		e.execAsOwner(t, fmt.Sprintf(`DROP TRIGGER IF EXISTS %s ON %s; DROP FUNCTION IF EXISTS %s(); DROP SEQUENCE IF EXISTS %s;`, trg, table, fn, seq))
	})
}

// pass runs one sync pass of the env's account the way the scheduler does and returns what SyncAccount returned.
func (e *env) pass(t *testing.T) (resStatus, resDetail string, ok bool, retry time.Duration, newMsgs int) {
	t.Helper()
	ctx := context.Background()
	e.makeDue(t)
	claimed, err := e.st.ClaimExtAccounts(ctx, e.w.cfg.WorkerID, 100, time.Minute, e.w.cfg.Checker.Gate())
	if err != nil || len(claimed) != 1 {
		t.Fatalf("claim: %v (%d accounts)", err, len(claimed))
	}
	res, counts := e.w.SyncAccount(ctx, claimed[0])
	return res.Status, res.Detail, res.OK, res.Retry, counts.New
}

const (
	remoteMarkerID      = "REMOTE-MSGID-6f1c2b"   // goes in the Message-ID header (plaintext column ext_mail_messages.rfc_message_id)
	remoteMarkerSubject = "REMOTE-SUBJECT-9a77e0" // goes in the Subject (stored encrypted)
)

func deliverMarked(t *testing.T, e *env, n int) {
	t.Helper()
	for i := 0; i < n; i++ {
		id := fmt.Sprintf("%s-%d", remoteMarkerID, i)
		e.srv.Deliver(t, "INBOX", msg(id, remoteMarkerSubject, "body"))
	}
}

func assertNoRemoteText(t *testing.T, l *syncLog) {
	t.Helper()
	for _, marker := range []string{remoteMarkerID, remoteMarkerSubject} {
		if strings.Contains(l.raw(), marker) {
			t.Fatalf("the log contains remote-controlled text %q:\n%s", marker, l.raw())
		}
	}
}

// --- ExtendExtLease inside flush -------------------------------------------------------------------------------------------

func TestFlushLeaseExtendFailureIsLoggedAndTheSyncCarriesOn(t *testing.T) {
	// Baseline: no injection. Same mailbox, same pass.
	baseLog, baseOpt := captured()
	base := setup(t, imaptest.ImplicitTLS, "tls", baseOpt)
	deliverMarked(t, base, 3)
	bStatus, bDetail, bOK, _, bNew := base.pass(t)
	if !bOK || bNew != 3 {
		t.Fatalf("baseline pass: status=%q detail=%q ok=%v new=%d; want ok and 3 new", bStatus, bDetail, bOK, bNew)
	}
	if n := len(baseLog.byMsg(t, "lease extend failed")); n != 0 {
		t.Fatalf("baseline logged %d lease-extend failures", n)
	}

	// Injection: the FIRST lease extension (the one in flush, which runs before the post-folder one) fails once.
	l, opt := captured()
	e := setup(t, imaptest.ImplicitTLS, "tls", opt)
	deliverMarked(t, e, 3)
	e.failOnce(t, "lease", "ext_mail_accounts", "UPDATE",
		fmt.Sprintf(`NEW.id = '%s' AND NEW.lease_owner IS NOT DISTINCT FROM OLD.lease_owner AND NEW.lease_until IS NOT NULL AND NEW.lease_until IS DISTINCT FROM OLD.lease_until`, e.acct.ID),
		`'injected-lease-failure'`, true)
	status, detail, ok, retry, newMsgs := e.pass(t)

	// 1. logged, once, with identifiers and the database error.
	recs := l.byMsg(t, "lease extend failed")
	if len(recs) != 1 {
		t.Fatalf("want exactly 1 \"lease extend failed\" record, got %d; log:\n%s", len(recs), l.raw())
	}
	r := recs[0]
	if r["level"] != "WARN" || r["account"] != e.acct.ID || r["folder"] == nil || r["folder"] == "" {
		t.Fatalf("record lacks level/account/folder: %v", r)
	}
	if s, _ := r["err"].(string); !strings.Contains(s, "injected-lease-failure") {
		t.Fatalf("record does not carry the database error: %v", r)
	}
	// 2. nothing remote-controlled in the log.
	assertNoRemoteText(t, l)
	// 3. control flow identical to the baseline: the failure did not abort the ingest and did not read as a lost lease.
	if status != bStatus || detail != bDetail || ok != bOK || newMsgs != bNew || retry <= 0 {
		t.Fatalf("control flow changed: got status=%q detail=%q ok=%v new=%d retry=%v; baseline status=%q detail=%q ok=%v new=%d",
			status, detail, ok, newMsgs, retry, bStatus, bDetail, bOK, bNew)
	}
	if got := len(e.list(t, store.ExtListFilter{})); got != 3 {
		t.Fatalf("%d messages stored, want all 3 despite the lease-extend failure", got)
	}
}

// --- SetExtFolderState in SyncAccount --------------------------------------------------------------------------------------

func TestFolderStateWriteFailureIsLoggedWithoutRemoteTextAndTheSyncOutcomeIsUnchanged(t *testing.T) {
	// The folder sync itself fails on the first message insert; the injected error embeds the remote Message-ID, like a
	// Postgres "Failing row contains (...)" detail would.
	insertFail := func(e *env) {
		e.failOnce(t, "ins", "ext_mail_messages", "INSERT",
			fmt.Sprintf(`NEW.account_id = '%s'`, e.acct.ID),
			`'injected-insert-failure for message-id %', NEW.rfc_message_id`, false)
	}

	// Baseline: the folder sync fails but the state write succeeds.
	baseLog, baseOpt := captured()
	base := setup(t, imaptest.ImplicitTLS, "tls", baseOpt)
	deliverMarked(t, base, 2)
	insertFail(base)
	bStatus, bDetail, bOK, bRetry, _ := base.pass(t)
	if bOK || bDetail != "folder_failed" || bStatus != "active" || bRetry <= 0 {
		t.Fatalf("baseline: status=%q detail=%q ok=%v retry=%v; want active/folder_failed, not ok", bStatus, bDetail, bOK, bRetry)
	}
	if n := len(baseLog.byMsg(t, "folder state write failed")); n != 0 {
		t.Fatalf("baseline logged %d state-write failures", n)
	}
	if got := len(baseLog.byMsg(t, "folder sync failed")); got != 1 {
		t.Fatalf("baseline: want 1 \"folder sync failed\", got %d", got)
	}
	assertNoRemoteText(t, baseLog)

	// Injection: additionally make the state write itself fail.
	l, opt := captured()
	e := setup(t, imaptest.ImplicitTLS, "tls", opt)
	deliverMarked(t, e, 2)
	insertFail(e)
	e.failOnce(t, "state", "ext_mail_folders", "UPDATE",
		fmt.Sprintf(`NEW.account_id = '%s' AND NEW.last_error IS NOT NULL`, e.acct.ID),
		`'injected-state-failure'`, false)
	status, detail, ok, retry, _ := e.pass(t)

	// 1. logged with identifiers and the database error.
	recs := l.byMsg(t, "folder state write failed")
	if len(recs) != 1 {
		t.Fatalf("want exactly 1 \"folder state write failed\", got %d; log:\n%s", len(recs), l.raw())
	}
	r := recs[0]
	if r["level"] != "ERROR" || r["account"] != e.acct.ID || r["folder"] == nil || r["folder"] == "" {
		t.Fatalf("record lacks level/account/folder: %v", r)
	}
	if s, _ := r["err"].(string); !strings.Contains(s, "injected-state-failure") {
		t.Fatalf("record does not carry the database error: %v", r)
	}
	// ...and the pre-existing sync-failure line is still there, carrying only a class.
	sf := l.byMsg(t, "folder sync failed")
	if len(sf) != 1 || sf[0]["class"] != "error" {
		t.Fatalf("\"folder sync failed\" record missing or not class-only: %v", sf)
	}
	if _, has := sf[0]["err"]; has {
		t.Fatalf("\"folder sync failed\" must not carry the error text: %v", sf[0])
	}
	// 2. nothing remote-controlled in the log (the sync error text itself contained the Message-ID marker).
	assertNoRemoteText(t, l)
	// 3. identical outcome to the baseline.
	if status != bStatus || detail != bDetail || ok != bOK || retry <= 0 {
		t.Fatalf("control flow changed: got status=%q detail=%q ok=%v retry=%v; baseline status=%q detail=%q ok=%v",
			status, detail, ok, retry, bStatus, bDetail, bOK)
	}
}

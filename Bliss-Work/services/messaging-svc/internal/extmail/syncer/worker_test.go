package syncer

// End-to-end sync against a real IMAP server (go-imap's memory server, real TLS)
// and a real Postgres with RLS enforced. Opt-in: MESSAGING_TEST_DATABASE_URL.

import (
	"context"
	"io"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/emersion/go-imap/v2"
	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/extmail/exttest"
	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/extmail/netguard"
	"github.com/task-board/messaging-svc/internal/store"
)

type env struct {
	st     *store.Store
	srv    *imaptest.Server
	w      *Worker
	org    string
	user   string
	acct   *store.ExtAccount
	nowVal time.Time
}

func newID() string { return uuid.Must(uuid.NewV7()).String() }

func setup(t *testing.T, mode imaptest.Mode, sec string, mut func(*Config)) *env {
	t.Helper()
	st := exttest.OpenStore(t)
	exttest.ParkOtherAccounts(t, st)
	srv := imaptest.Start(t, mode)
	cfg := Config{
		WorkerID: "test-" + newID()[:8], Policy: netguard.Policy{AllowPrivate: true, Ports: []int{srv.Port}},
		TLSRoots: srv.Roots, Logger: slog.New(slog.NewTextHandler(io.Discard, nil)),
		SyncEvery: time.Minute, PollEvery: 50 * time.Millisecond,
	}
	if mut != nil {
		mut(&cfg)
	}
	e := &env{st: st, srv: srv, org: newID(), user: newID(), w: New(st, nil, cfg)}
	// The org is on the plan that includes generic IMAP; entitlement itself is
	// tested in entitlement_test.go.
	if err := st.UpsertExtOrgState(context.Background(), store.ExtOrgState{OrgID: e.org, Plan: "enterprise", Source: "auth-svc"}); err != nil {
		t.Fatal(err)
	}
	a, err := st.CreateExtAccount(context.Background(), store.CreateExtAccountInput{
		OrgID: e.org, UserID: e.user, Provider: "imap", AuthKind: "password", Email: srv.User, Username: srv.User,
		Secret: srv.Pass, IMAPHost: srv.Host, IMAPPort: srv.Port, IMAPSecurity: sec,
		SMTPHost: "smtp.example.com", SMTPPort: 465, SMTPSecurity: "tls",
	})
	if err != nil {
		t.Fatal(err)
	}
	e.acct = a
	return e
}

// syncNow makes the account due and runs one pass.
func (e *env) syncNow(t *testing.T) {
	t.Helper()
	e.makeDue(t)
	if n := e.w.RunOnce(context.Background()); n != 1 {
		t.Fatalf("RunOnce processed %d accounts, want 1", n)
	}
}

func (e *env) makeDue(t *testing.T) {
	t.Helper()
	ctx := context.Background()
	tx, _ := e.st.Pool().Begin(ctx)
	defer tx.Rollback(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	if _, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET next_sync_at = now() - interval '1 second', lease_until = NULL, lease_owner = NULL WHERE id = $1`, e.acct.ID); err != nil {
		t.Fatal(err)
	}
	_ = tx.Commit(ctx)
}

func (e *env) list(t *testing.T, f store.ExtListFilter) []store.ExtMessageSummary {
	t.Helper()
	var all []store.ExtMessageSummary
	var cur *store.ExtCursor
	for {
		page, next, err := e.st.ListExtMessages(context.Background(), e.org, e.user, f, cur, 100)
		if err != nil {
			t.Fatal(err)
		}
		all = append(all, page...)
		if next == nil {
			return all
		}
		cur = next
	}
}

func (e *env) account(t *testing.T) *store.ExtAccount {
	t.Helper()
	a, err := e.st.GetExtAccount(context.Background(), e.org, e.user, e.acct.ID)
	if err != nil {
		t.Fatal(err)
	}
	return a
}

func msg(id, subject, body string) string {
	return "From: Bob <bob@example.org>\nTo: alice@example.com\nSubject: " + subject + "\nMessage-ID: <" + id + "@example.org>\nDate: Mon, 02 Jan 2026 15:04:05 +0000\nContent-Type: text/plain; charset=utf-8\n\n" + body + "\n"
}

const withAttachment = `From: Carol <carol@example.org>
To: alice@example.com
Subject: Report
Message-ID: <att@example.org>
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary="B"

--B
Content-Type: text/plain

see attached
--B
Content-Type: application/pdf; name="r.pdf"
Content-Disposition: attachment; filename="r.pdf"
Content-Transfer-Encoding: base64

JVBERi0xLjQK
--B--
`

const hostileHTML = `From: Eve <eve@example.org>
To: alice@example.com
Subject: Click me
Message-ID: <evil@example.org>
Content-Type: text/html

<p>hi</p><script>alert(1)</script><img src="https://tracker.example/p.gif"><a href="javascript:alert(2)">x</a>
`

func TestFirstSyncIsCompleteAndIdempotent(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", msg("1", "First", "hello one"))
	e.srv.Deliver(t, "INBOX", msg("2", "Second", "hello two"), imap.FlagSeen)
	e.srv.Deliver(t, "INBOX", withAttachment)
	e.srv.Deliver(t, "INBOX", hostileHTML)
	e.srv.Deliver(t, "Sent", msg("3", "Outgoing", "from me"), imap.FlagSeen)
	e.srv.Deliver(t, "Junk", msg("4", "Spam", "buy now"))

	e.syncNow(t)

	got := e.list(t, store.ExtListFilter{})
	if len(got) != 5 { // 4 inbox + 1 sent; junk is not mirrored
		t.Fatalf("got %d messages, want 5: %+v", len(got), got)
	}
	for _, m := range got {
		if m.Source != store.SourceExternal || m.AccountID != e.acct.ID || m.AccountEmail != e.srv.User {
			t.Fatalf("bad row: %+v", m)
		}
		if m.Subject == "Spam" {
			t.Fatal("junk folder was mirrored")
		}
	}
	if sent := e.list(t, store.ExtListFilter{Folder: "sent"}); len(sent) != 1 || sent[0].Subject != "Outgoing" || !sent[0].IsRead {
		t.Fatalf("sent: %+v", sent)
	}
	if unread := e.list(t, store.ExtListFilter{Folder: "inbox", UnreadOnly: true}); len(unread) != 3 {
		t.Fatalf("unread: %d", len(unread))
	}

	// Attachment metadata, no bytes; hostile HTML neutralised.
	var attID, evilID string
	for _, m := range got {
		switch m.Subject {
		case "Report":
			d, err := e.st.GetExtMessage(context.Background(), e.org, e.user, m.ID)
			if err != nil {
				t.Fatal(err)
			}
			if len(d.Attachments) != 1 || d.Attachments[0].Filename != "r.pdf" || d.Attachments[0].Verdict != "unscanned" || d.Attachments[0].Size != 9 {
				t.Fatalf("attachments: %+v", d.Attachments)
			}
			if d.From.Address != "carol@example.org" || !d.HasAttachments || !strings.Contains(d.BodyText, "see attached") {
				t.Fatalf("detail: %+v", d)
			}
			attID = d.Attachments[0].ID
		case "Click me":
			evilID = m.ID
		}
	}
	if attID == "" || evilID == "" {
		t.Fatal("expected messages missing")
	}
	d, _ := e.st.GetExtMessage(context.Background(), e.org, e.user, evilID)
	for _, bad := range []string{"<script", "javascript:", "tracker.example", "alert("} {
		if strings.Contains(strings.ToLower(d.BodyHTML), bad) {
			t.Fatalf("stored HTML still contains %q: %s", bad, d.BodyHTML)
		}
	}

	a := e.account(t)
	if a.Status != "active" || a.LastSuccessAt == nil {
		t.Fatalf("account: %+v", a)
	}

	// Second pass: nothing new, nothing duplicated.
	e.syncNow(t)
	if again := e.list(t, store.ExtListFilter{}); len(again) != 5 {
		t.Fatalf("second sync changed the count: %d", len(again))
	}

	// Sync is read-only on the server: nothing became \Seen, nothing moved.
	c, err := imapc.Dial(context.Background(), imapc.Config{Host: e.srv.Host, Port: e.srv.Port, Security: imapc.SecurityTLS,
		Username: e.srv.User, Password: e.srv.Pass, Policy: netguard.Policy{AllowPrivate: true, Ports: []int{e.srv.Port}}}.TestTLS(e.srv.Roots))
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	if st, _ := c.Select("INBOX", false); st.Exists != 4 {
		t.Fatalf("server inbox has %d messages, want 4", st.Exists)
	}
	uids, _ := c.SearchUIDs(time.Time{})
	fl, _ := c.FetchFlags(uids)
	seen := 0
	for _, f := range fl {
		if f.Seen {
			seen++
		}
	}
	if seen != 1 {
		t.Fatalf("sync altered server flags: %d seen, want 1", seen)
	}
}

func TestPicksUpFlagChangesAndServerSideDeletes(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	u1 := e.srv.Deliver(t, "INBOX", msg("1", "One", "a"))
	u2 := e.srv.Deliver(t, "INBOX", msg("2", "Two", "b"))
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 2 {
		t.Fatalf("initial %d", n)
	}

	// Another client reads + stars One and deletes (moves to Trash) Two.
	c, err := imapc.Dial(context.Background(), imapc.Config{Host: e.srv.Host, Port: e.srv.Port, Security: imapc.SecurityTLS,
		Username: e.srv.User, Password: e.srv.Pass, Policy: netguard.Policy{AllowPrivate: true, Ports: []int{e.srv.Port}}}.TestTLS(e.srv.Roots))
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	_, _ = c.Select("INBOX", true)
	_ = c.SetFlags([]uint32{u1}, true, imap.FlagSeen, imap.FlagFlagged)
	if err := c.MoveTo([]uint32{u2}, "Trash"); err != nil {
		t.Fatal(err)
	}

	e.syncNow(t)
	inbox := e.list(t, store.ExtListFilter{Folder: "inbox"})
	if len(inbox) != 1 || inbox[0].Subject != "One" || !inbox[0].IsRead || !inbox[0].IsStarred {
		t.Fatalf("inbox after external changes: %+v", inbox)
	}
	if trash := e.list(t, store.ExtListFilter{Folder: "trash"}); len(trash) != 1 || trash[0].Subject != "Two" {
		t.Fatalf("trash: %+v", trash)
	}
}

func TestUIDValidityChangeDiscardsTheMirror(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", msg("1", "Old", "x"))
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 1 {
		t.Fatal(n)
	}
	// Mailbox recreated: same name, new UIDVALIDITY, different content.
	if err := e.srv.Mem.Delete("INBOX"); err != nil {
		t.Fatal(err)
	}
	if err := e.srv.Mem.Create("INBOX", nil); err != nil {
		t.Fatal(err)
	}
	e.srv.Deliver(t, "INBOX", msg("9", "Brand new", "y"))
	e.syncNow(t)
	got := e.list(t, store.ExtListFilter{Folder: "inbox"})
	if len(got) != 1 || got[0].Subject != "Brand new" {
		t.Fatalf("stale mail survived a UIDVALIDITY change: %+v", got)
	}
}

func TestRetentionWindowAndNeverDeletesOnProvider(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.DeliverAt(t, "INBOX", msg("old", "Ancient", "x"), time.Now().AddDate(0, 0, -200))
	e.srv.Deliver(t, "INBOX", msg("new", "Recent", "y"))
	e.syncNow(t)
	got := e.list(t, store.ExtListFilter{})
	if len(got) != 1 || got[0].Subject != "Recent" {
		t.Fatalf("90-day window not applied: %+v", got)
	}
	// The old message is still on the provider.
	c, _ := imapc.Dial(context.Background(), imapc.Config{Host: e.srv.Host, Port: e.srv.Port, Security: imapc.SecurityTLS,
		Username: e.srv.User, Password: e.srv.Pass, Policy: netguard.Policy{AllowPrivate: true, Ports: []int{e.srv.Port}}}.TestTLS(e.srv.Roots))
	defer c.Close()
	if st, _ := c.Select("INBOX", false); st.Exists != 2 {
		t.Fatalf("provider lost mail: %d", st.Exists)
	}

	// Shrinking retention prunes LOCALLY on the next pass; the provider is untouched.
	d := 1
	if err := e.st.UpdateExtAccountSettings(context.Background(), e.org, e.user, e.acct.ID, &d, nil); err != nil {
		t.Fatal(err)
	}
	e.srv.DeliverAt(t, "INBOX", msg("mid", "Last week", "z"), time.Now().AddDate(0, 0, -7))
	e.syncNow(t)
	_ = e.list(t, store.ExtListFilter{})
	if st, _ := c.Select("INBOX", false); st.Exists != 3 {
		t.Fatalf("provider mail count changed by local retention: %d", st.Exists)
	}
}

func TestOversizeMessageIsStoredHeaderOnly(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.MaxMessage = 2048 })
	e.srv.Deliver(t, "INBOX", msg("big", "Huge one", strings.Repeat("x", 10000)))
	e.srv.Deliver(t, "INBOX", msg("small", "Small one", "ok"))
	e.syncNow(t)
	for _, m := range e.list(t, store.ExtListFilter{}) {
		d, _ := e.st.GetExtMessage(context.Background(), e.org, e.user, m.ID)
		switch m.Subject {
		case "Huge one":
			if d.BodyState != "headers_only" || d.BodyText != "" {
				t.Fatalf("oversize body was downloaded: %q %q", d.BodyState, d.BodyText)
			}
		case "Small one":
			if d.BodyState != "full" || d.BodyText == "" {
				t.Fatalf("%+v", d)
			}
		}
	}
}

func TestAuthFailureNeedsReauthAndIsNotRetried(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	if err := e.st.ReplaceExtAccountSecret(context.Background(), e.org, e.user, e.acct.ID, "wrong-password"); err != nil {
		t.Fatal(err)
	}
	e.makeDue(t)
	e.w.RunOnce(context.Background())
	a := e.account(t)
	if a.Status != "needs_reauth" || a.StatusDetail != "auth_failed" {
		t.Fatalf("%+v", a)
	}
	// Due again, but a needs_reauth account is never claimed — no lockout spiral.
	e.makeDue(t)
	if n := e.w.RunOnce(context.Background()); n != 0 {
		t.Fatalf("needs_reauth account was retried (%d)", n)
	}
}

func TestInsecureServerIsRefusedAndNoCredentialIsSent(t *testing.T) {
	e := setup(t, imaptest.PlainOnly, "starttls", nil)
	e.syncNow(t)
	a := e.account(t)
	if a.StatusDetail != "tls_failed" || a.Status != "active" || a.ConsecutiveFailures != 1 {
		t.Fatalf("%+v", a)
	}
	if n := len(e.list(t, store.ExtListFilter{})); n != 0 {
		t.Fatal("mail was ingested over a cleartext connection")
	}
}

func TestBlockedHostIsAPermanentError(t *testing.T) {
	// Default policy: loopback is forbidden, so the server dial must be refused.
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.Policy = netguard.Policy{} })
	e.syncNow(t)
	a := e.account(t)
	if a.Status != "error" || a.StatusDetail != "blocked_host" {
		t.Fatalf("%+v", a)
	}
}

func TestConcurrentWorkersNeverSyncOneAccountTwice(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	for i := 0; i < 20; i++ {
		e.srv.Deliver(t, "INBOX", msg(newID(), "m", "body"))
	}
	e.makeDue(t)
	var wg sync.WaitGroup
	var mu sync.Mutex
	total := 0
	for i := 0; i < 5; i++ {
		w := New(e.st, nil, Config{WorkerID: "w" + string(rune('a'+i)), Policy: e.w.cfg.Policy, TLSRoots: e.srv.Roots,
			Logger: slog.New(slog.NewTextHandler(io.Discard, nil))})
		wg.Add(1)
		go func() {
			defer wg.Done()
			n := w.RunOnce(context.Background())
			mu.Lock()
			total += n
			mu.Unlock()
		}()
	}
	wg.Wait()
	if total != 1 {
		t.Fatalf("account was synced %d times concurrently, want exactly 1", total)
	}
	if n := len(e.list(t, store.ExtListFilter{})); n != 20 {
		t.Fatalf("%d messages, want 20 (duplicate or missing)", n)
	}
}

func TestInterruptedSyncResumesWithoutDuplicates(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.BatchSize = 3 })
	for i := 0; i < 10; i++ {
		e.srv.Deliver(t, "INBOX", msg(newID(), "m", "body"))
	}
	// The worker is killed (context cancelled) right after its first committed
	// batch — mid-folder, with some mail stored and the rest not.
	ctx, cancel := context.WithCancel(context.Background())
	e.w.cfg.afterFlush = cancel
	e.makeDue(t)
	claimed, err := e.st.ClaimExtAccounts(ctx, e.w.cfg.WorkerID, 100, time.Minute, e.w.cfg.Checker.Gate())
	if err != nil || len(claimed) != 1 {
		t.Fatalf("claim: %v %d", err, len(claimed))
	}
	res, _ := e.w.SyncAccount(ctx, claimed[0])
	if res.OK {
		t.Fatal("an interrupted pass must not report success")
	}
	partial := len(e.list(t, store.ExtListFilter{}))
	if partial == 0 || partial >= 10 {
		t.Fatalf("expected a partial mirror after the interruption, got %d of 10", partial)
	}

	// "Restart": the dead worker's lease is gone; a fresh worker finishes the job.
	e.w.cfg.afterFlush = nil
	e.makeDue(t)
	e.w.RunOnce(context.Background())
	if n := len(e.list(t, store.ExtListFilter{})); n != 10 {
		t.Fatalf("after recovery: %d messages, want exactly 10", n)
	}
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 10 {
		t.Fatalf("after another pass: %d", n)
	}
}

func TestOwnerAndTenantIsolationOfSyncedMail(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", msg("1", "Private", "secret"))
	e.syncNow(t)
	m := e.list(t, store.ExtListFilter{})[0]

	colleague, otherOrg := newID(), newID()
	if _, err := e.st.GetExtMessage(context.Background(), e.org, colleague, m.ID); err == nil {
		t.Fatal("a colleague in the same org could open the message")
	}
	if _, err := e.st.GetExtMessage(context.Background(), otherOrg, e.user, m.ID); err == nil {
		t.Fatal("another org could open the message")
	}
	if l, _, _ := e.st.ListExtMessages(context.Background(), e.org, colleague, store.ExtListFilter{}, nil, 50); len(l) != 0 {
		t.Fatalf("colleague listing leaked %d rows", len(l))
	}
	if l, _, _ := e.st.ListExtMessages(context.Background(), otherOrg, e.user, store.ExtListFilter{}, nil, 50); len(l) != 0 {
		t.Fatalf("cross-org listing leaked %d rows", len(l))
	}
}

func TestSearchPaginationAndAccountFilter(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	for i := 0; i < 7; i++ {
		e.srv.Deliver(t, "INBOX", msg(newID(), "Invoice "+string(rune('A'+i)), "pay up"))
	}
	e.srv.Deliver(t, "INBOX", msg(newID(), "Lunch", "tacos"))
	e.syncNow(t)

	var seen []string
	var cur *store.ExtCursor
	for {
		page, next, err := e.st.ListExtMessages(context.Background(), e.org, e.user, store.ExtListFilter{Query: "invoice"}, cur, 3)
		if err != nil {
			t.Fatal(err)
		}
		for _, m := range page {
			seen = append(seen, m.Subject)
		}
		if next == nil {
			break
		}
		cur = next
	}
	if len(seen) != 7 {
		t.Fatalf("search paged to %d results, want 7: %v", len(seen), seen)
	}
	uniq := map[string]bool{}
	for _, s := range seen {
		uniq[s] = true
	}
	if len(uniq) != 7 {
		t.Fatalf("pagination repeated rows: %v", seen)
	}
	if l := e.list(t, store.ExtListFilter{AccountID: newID()}); len(l) != 0 {
		t.Fatal("account filter ignored")
	}
}

// One hostile message must not be able to stop the rest of a mailbox from syncing.
func TestPoisonedHeadersCannotWedgeTheSync(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", msg("before", "Good before", "ok"))
	e.srv.Deliver(t, "INBOX", "From: evil@example.org\nSubject: Poison\nMessage-ID: <a\x00b@x>\nIn-Reply-To: <\xff\xfe@x>\nReferences: <r\x00@x>\nContent-Type: text/plain\n\nhi\n")
	e.srv.Deliver(t, "INBOX", msg("after", "Good after", "ok"))
	e.syncNow(t)
	subjects := map[string]bool{}
	for _, m := range e.list(t, store.ExtListFilter{}) {
		subjects[m.Subject] = true
	}
	for _, want := range []string{"Good before", "Poison", "Good after"} {
		if !subjects[want] {
			t.Fatalf("%q missing; one poisoned message stopped the sync (have %v)", want, subjects)
		}
	}
	if a := e.account(t); a.StatusDetail == "folder_failed" || a.Status != "active" {
		t.Fatalf("%+v", a)
	}
}

func TestPerAccountMirrorCapStopsGrowthAndSaysSo(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) { c.MaxMessages = 5 })
	for i := 0; i < 12; i++ {
		e.srv.Deliver(t, "INBOX", msg(newID(), "m", "body"))
	}
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 5 {
		t.Fatalf("mirrored %d, cap is 5", n)
	}
	if a := e.account(t); a.StatusDetail != "quota_exceeded" || a.Status != "active" {
		t.Fatalf("%+v", a)
	}
	e.syncNow(t) // and it does not creep past the cap on later passes
	if n := len(e.list(t, store.ExtListFilter{})); n != 5 {
		t.Fatalf("grew to %d", n)
	}
}

func TestDeactivatedMembersMailboxIsNotSynced(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", msg("1", "x", "y"))
	ctx := context.Background()
	tx, _ := e.st.Pool().Begin(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	if _, err := tx.Exec(ctx, `INSERT INTO user_projection (user_id, org_id, username, display_name, active) VALUES ($1,$2,'gone','Gone',false)`, e.user, e.org); err != nil {
		t.Fatal(err)
	}
	_ = tx.Commit(ctx)
	e.makeDue(t)
	if n := e.w.RunOnce(ctx); n != 0 {
		t.Fatalf("a deactivated member's mailbox was synced (%d)", n)
	}
	if len(e.list(t, store.ExtListFilter{})) != 0 {
		t.Fatal("mail was ingested for a deactivated member")
	}
}

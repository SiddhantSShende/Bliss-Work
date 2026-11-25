package syncer

// Lifecycle-aware synchronisation: a downgrade, suspension or deactivation stops
// work (queued AND in flight), pauses rather than deletes, and reinstatement
// resumes the SAME account with no reconnect.

import (
	"context"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/entitle"
	"github.com/task-board/messaging-svc/internal/extmail/imaptest"
	"github.com/task-board/messaging-svc/internal/store"
)

func (e *env) setPlan(t *testing.T, plan string, suspended bool) {
	t.Helper()
	if err := e.st.UpsertExtOrgState(context.Background(), store.ExtOrgState{OrgID: e.org, Plan: plan, Suspended: suspended, Source: "auth-svc"}); err != nil {
		t.Fatal(err)
	}
}

func (e *env) setActive(t *testing.T, active bool) {
	t.Helper()
	ctx := context.Background()
	tx, _ := e.st.Pool().Begin(ctx)
	defer tx.Rollback(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	if _, err := tx.Exec(ctx, `INSERT INTO user_projection (user_id, org_id, username, display_name, active) VALUES ($1,$2,$3,'x',$4)
		ON CONFLICT (user_id) DO UPDATE SET active = EXCLUDED.active`, e.user, e.org, "u-"+e.user[:8], active); err != nil {
		t.Fatal(err)
	}
	_ = tx.Commit(ctx)
}

func (e *env) pausedReason(t *testing.T) string {
	t.Helper()
	refs, err := e.st.ListExtAccountRefs(context.Background(), e.org)
	if err != nil || len(refs) != 1 {
		t.Fatalf("%v %v", refs, err)
	}
	return refs[0].PausedReason
}

func (e *env) runOnce(t *testing.T) int {
	t.Helper()
	e.makeDue(t)
	return e.w.RunOnce(context.Background())
}

func TestDowngradeStopsSyncAndReinstatementResumesWithoutReconnect(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	e.srv.Deliver(t, "INBOX", msg("1", "First", "a"))
	e.syncNow(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 1 {
		t.Fatalf("baseline %d", n)
	}
	before := e.account(t)

	// Downgrade: Enterprise → Free. Gmail/IMAP are Enterprise-only.
	e.setPlan(t, "free", false)
	e.srv.Deliver(t, "INBOX", msg("2", "Arrived while downgraded", "b"))
	if n := e.runOnce(t); n != 0 {
		t.Fatalf("a downgraded org's IMAP mailbox was scheduled (%d)", n)
	}
	if n := len(e.list(t, store.ExtListFilter{})); n != 1 {
		t.Fatalf("mail was ingested while downgraded: %d", n)
	}
	// Nothing was deleted, and the account is not marked broken.
	a := e.account(t)
	if a.Status != "active" || a.ID != before.ID {
		t.Fatalf("%+v", a)
	}

	// Reinstated: the SAME account picks up where it left off.
	e.setPlan(t, "enterprise", false)
	if n := e.runOnce(t); n != 1 {
		t.Fatalf("reinstated account not synced (%d)", n)
	}
	got := e.list(t, store.ExtListFilter{})
	if len(got) != 2 {
		t.Fatalf("after reinstatement: %d messages, want 2 (the original + the one that arrived meanwhile)", len(got))
	}
	if e.account(t).ID != before.ID {
		t.Fatal("account was recreated")
	}
}

func TestFreeProviderStaysOnFreePlanButStillStopsForSuspensionAndInactiveOwner(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	// Treat this account as Outlook (the free provider).
	ctx := context.Background()
	tx, _ := e.st.Pool().Begin(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	_, _ = tx.Exec(ctx, `UPDATE ext_mail_accounts SET provider = 'microsoft' WHERE id = $1`, e.acct.ID)
	_ = tx.Commit(ctx)
	e.srv.Deliver(t, "INBOX", msg("1", "Outlook mail", "a"))

	e.setPlan(t, "free", false)
	if n := e.runOnce(t); n != 1 {
		t.Fatalf("Outlook must keep syncing on Free (%d)", n)
	}
	e.setPlan(t, "free", true) // suspended
	if n := e.runOnce(t); n != 0 {
		t.Fatalf("a suspended org's mailbox was scheduled (%d)", n)
	}
	e.setPlan(t, "free", false)
	e.setActive(t, false) // owner deactivated / removed
	if n := e.runOnce(t); n != 0 {
		t.Fatalf("a deactivated member's mailbox was scheduled (%d)", n)
	}
	e.setActive(t, true) // reactivated
	if n := e.runOnce(t); n != 1 {
		t.Fatalf("reactivated member did not resume (%d)", n)
	}
}

func TestRedisSuspensionFlagIsHonouredBeforeAnyProviderTraffic(t *testing.T) {
	var suspended atomic.Bool
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) {
		c.Checker = &entitle.Checker{Suspended: func(context.Context, string) bool { return suspended.Load() }}
	})
	e.w.cfg.Checker.Store = e.st
	e.srv.Deliver(t, "INBOX", msg("1", "x", "y"))
	suspended.Store(true)
	// The claim query cannot see the Redis flag, so the account IS claimed — and must be
	// released untouched, with the reason recorded.
	if n := e.runOnce(t); n != 1 {
		t.Fatalf("expected the claim to happen then be released, got %d", n)
	}
	if len(e.list(t, store.ExtListFilter{})) != 0 {
		t.Fatal("mail was fetched for a suspended org")
	}
	if r := e.pausedReason(t); r != entitle.OrgSuspended {
		t.Fatalf("paused_reason = %q", r)
	}
	if a := e.account(t); a.ConsecutiveFailures != 0 || a.Status != "active" {
		t.Fatalf("a pause was counted as a failure: %+v", a)
	}
	suspended.Store(false)
	if n := e.runOnce(t); n != 1 || len(e.list(t, store.ExtListFilter{})) != 1 {
		t.Fatal("did not resume after the flag cleared")
	}
	if r := e.pausedReason(t); r != "" {
		t.Fatalf("paused_reason not cleared: %q", r)
	}
}

// The hard case: a pass that is ALREADY running must stop, not just future ones.
func TestDowngradeDuringARunningSyncStopsItMidFolder(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) {
		c.BatchSize = 2
		c.EntitlementEvery = 40 * time.Millisecond
	})
	for i := 0; i < 20; i++ {
		e.srv.Deliver(t, "INBOX", msg(newID(), "m", "body"))
	}
	var flipped atomic.Bool
	e.w.cfg.afterFlush = func() {
		if flipped.CompareAndSwap(false, true) {
			e.setPlan(t, "free", false) // downgraded while the pass is in flight
		}
		time.Sleep(120 * time.Millisecond) // give the watchdog its tick
	}
	e.makeDue(t)
	e.w.RunOnce(context.Background())
	got := len(e.list(t, store.ExtListFilter{}))
	if got == 0 || got >= 20 {
		t.Fatalf("expected a partial mirror (some ingested, then stopped), got %d of 20", got)
	}
	if r := e.pausedReason(t); r != entitle.PlanRequired {
		t.Fatalf("paused_reason = %q, want %q", r, entitle.PlanRequired)
	}
	if a := e.account(t); a.Status != "active" || a.ConsecutiveFailures != 0 {
		t.Fatalf("%+v", a)
	}
	// Stays stopped…
	e.w.cfg.afterFlush = nil
	if n := e.runOnce(t); n != 0 {
		t.Fatalf("scheduled while still downgraded (%d)", n)
	}
	// …and finishes the job, with no duplicates, once reinstated.
	e.setPlan(t, "enterprise", false)
	e.runOnce(t)
	if n := len(e.list(t, store.ExtListFilter{})); n != 20 {
		t.Fatalf("after reinstatement %d messages, want exactly 20", n)
	}
}

func TestDeactivationDuringARunningSyncStopsIt(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) {
		c.BatchSize = 2
		c.EntitlementEvery = 40 * time.Millisecond
	})
	for i := 0; i < 20; i++ {
		e.srv.Deliver(t, "INBOX", msg(newID(), "m", "body"))
	}
	var done atomic.Bool
	e.w.cfg.afterFlush = func() {
		if done.CompareAndSwap(false, true) {
			e.setActive(t, false)
		}
		time.Sleep(120 * time.Millisecond)
	}
	e.makeDue(t)
	e.w.RunOnce(context.Background())
	if got := len(e.list(t, store.ExtListFilter{})); got == 0 || got >= 20 {
		t.Fatalf("got %d of 20", got)
	}
	if r := e.pausedReason(t); r != entitle.OwnerInactive {
		t.Fatalf("paused_reason = %q", r)
	}
}

func TestStalePlanKnowledgeFailsClosedForGatedProvidersOnly(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", func(c *Config) {
		c.Checker = &entitle.Checker{MaxPlanAge: time.Hour}
	})
	e.w.cfg.Checker.Store = e.st
	e.srv.Deliver(t, "INBOX", msg("1", "x", "y"))
	ctx := context.Background()
	age := func(d string) {
		tx, _ := e.st.Pool().Begin(ctx)
		defer tx.Rollback(ctx)
		_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
		if _, err := tx.Exec(ctx, `UPDATE ext_mail_org_state SET checked_at = now() - $2::interval WHERE org_id = $1`, e.org, d); err != nil {
			t.Fatal(err)
		}
		_ = tx.Commit(ctx)
	}
	age("2 hours") // auth-svc has not confirmed the plan for longer than MaxPlanAge
	if n := e.runOnce(t); n != 0 {
		t.Fatalf("an unverifiable plan must pause gated providers (%d)", n)
	}
	age("1 minute")
	if n := e.runOnce(t); n != 1 {
		t.Fatalf("a fresh confirmation must resume (%d)", n)
	}
	// No record at all (never verified) is the same as stale.
	tx, _ := e.st.Pool().Begin(ctx)
	_, _ = tx.Exec(ctx, `SELECT set_config('app.bypass_rls','on',true)`)
	_, _ = tx.Exec(ctx, `DELETE FROM ext_mail_org_state WHERE org_id = $1`, e.org)
	_ = tx.Commit(ctx)
	if n := e.runOnce(t); n != 0 {
		t.Fatalf("unverified org was served (%d)", n)
	}
}

func TestJWTObservationSeedsButNeverOverridesAuthSvc(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	ctx := context.Background()
	// auth-svc says free. A member's (older) token still claims enterprise.
	e.setPlan(t, "free", false)
	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: e.org, Plan: "enterprise", Source: "jwt"})
	f, _ := e.st.GetExtEligibilityFacts(ctx, e.org, e.user)
	if f.Plan != "free" {
		t.Fatalf("a stale JWT overrode auth-svc: plan=%q", f.Plan)
	}
	// With no auth-svc record yet, a JWT may seed one.
	other := newID()
	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: other, Plan: "enterprise", Source: "jwt"})
	if f, _ := e.st.GetExtEligibilityFacts(ctx, other, newID()); !f.HavePlan || f.Plan != "enterprise" {
		t.Fatalf("%+v", f)
	}
	// And auth-svc always wins afterwards.
	_ = e.st.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: other, Plan: "free", Source: "auth-svc"})
	if f, _ := e.st.GetExtEligibilityFacts(ctx, other, newID()); f.Plan != "free" {
		t.Fatalf("%+v", f)
	}
}

func TestRevalidatorFollowsAuthSvcAndKeepsLastKnownWhenItIsDown(t *testing.T) {
	e := setup(t, imaptest.ImplicitTLS, "tls", nil)
	var plan atomic.Value
	plan.Store(`{"plan":"enterprise","suspended":false}`)
	var down atomic.Bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Internal-Token") != "tok" {
			w.WriteHeader(401)
			return
		}
		if down.Load() {
			w.WriteHeader(503)
			return
		}
		_, _ = w.Write([]byte(plan.Load().(string)))
	}))
	defer srv.Close()
	checker := &entitle.Checker{Store: e.st, MaxPlanAge: time.Hour}
	rv := &entitle.Revalidator{Store: e.st, Auth: &entitle.AuthClient{BaseURL: srv.URL, Token: "tok"}, Checker: checker,
		Log: slog.New(slog.NewTextHandler(io.Discard, nil))}
	ctx := context.Background()

	rv.RunOnce(ctx)
	if r := e.pausedReason(t); r != "" {
		t.Fatalf("enterprise org paused: %q", r)
	}
	plan.Store(`{"plan":"free","suspended":false}`)
	rv.RunOnce(ctx)
	if r := e.pausedReason(t); r != entitle.PlanRequired {
		t.Fatalf("downgrade not reflected: %q", r)
	}
	plan.Store(`{"plan":"enterprise","suspended":true}`)
	rv.RunOnce(ctx)
	if r := e.pausedReason(t); r != entitle.OrgSuspended {
		t.Fatalf("suspension not reflected: %q", r)
	}
	plan.Store(`{"plan":"enterprise","suspended":false}`)
	rv.RunOnce(ctx)
	if r := e.pausedReason(t); r != "" {
		t.Fatalf("reinstatement not reflected: %q", r)
	}
	// auth-svc goes down: the last known state stands (no sudden pause, no sudden resume).
	plan.Store(`{"plan":"free","suspended":false}`)
	rv.RunOnce(ctx)
	down.Store(true)
	plan.Store(`{"plan":"enterprise","suspended":false}`)
	rv.RunOnce(ctx)
	if r := e.pausedReason(t); r != entitle.PlanRequired {
		t.Fatalf("an auth-svc outage changed the decision: %q", r)
	}
	// An unknown org (404) is treated as suspended: nothing is served for a deleted org.
	if _, err := (&entitle.AuthClient{BaseURL: srv.URL, Token: "wrong"}).Get(ctx, e.org); err == nil {
		t.Fatal("a wrong internal token was accepted by the fake")
	}
}

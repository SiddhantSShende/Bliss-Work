package entitle

import (
	"context"
	"errors"
	"log/slog"
	"sync"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

// Revalidator is the periodic fallback: it asks auth-svc for every org that has
// mailboxes, records the answer, and refreshes each account's paused_reason so the
// UI can say WHY a mailbox is quiet. It is also what makes reinstatement automatic —
// the first pass after a plan is restored flips the record back and the next claim
// picks the account up.
type Revalidator struct {
	Store   *store.Store
	Auth    *AuthClient
	Checker *Checker
	Every   time.Duration
	Log     *slog.Logger
}

// Run loops until ctx ends.
func (r *Revalidator) Run(ctx context.Context) {
	every := r.Every
	if every <= 0 {
		every = 5 * time.Minute
	}
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		r.RunOnce(ctx)
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
	}
}

// RunOnce performs one pass over every org with mailboxes.
func (r *Revalidator) RunOnce(ctx context.Context) {
	orgs, err := r.Store.ExtOrgsWithAccounts(ctx)
	if err != nil {
		if ctx.Err() == nil {
			r.Log.Error("entitlement: list orgs failed", "err", err)
		}
		return
	}
	sem := make(chan struct{}, 4)
	var wg sync.WaitGroup
	for _, org := range orgs {
		wg.Add(1)
		sem <- struct{}{}
		go func() {
			defer wg.Done()
			defer func() { <-sem }()
			r.org(ctx, org)
		}()
	}
	wg.Wait()
}

func (r *Revalidator) org(ctx context.Context, org string) {
	if r.Auth.Configured() {
		qctx, cancel := context.WithTimeout(ctx, 8*time.Second)
		e, err := r.Auth.Get(qctx, org)
		cancel()
		switch {
		case err == nil:
			if err := r.Store.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: org, Plan: PlanFromEntitlement(e), Suspended: e.Suspended, Source: "auth-svc"}); err != nil {
				r.Log.Warn("entitlement: record failed", "org", org)
			}
			metrics.EntitlementChecks.WithLabelValues("ok").Inc()
		case errors.Is(err, ErrOrgGone):
			// The org no longer exists: treat as suspended so nothing is served while
			// the (separate) org-deletion purge removes the data.
			if err := r.Store.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: org, Plan: "free", Suspended: true, Source: "auth-svc"}); err != nil {
				r.Log.Warn("entitlement: record failed", "org", org, "state", "org_gone")
			}
			metrics.EntitlementChecks.WithLabelValues("org_gone").Inc()
		default:
			// auth-svc unreachable: keep the LAST KNOWN state. It is trusted until
			// MaxPlanAge, after which plan-gated mailboxes pause as "unverified".
			metrics.EntitlementChecks.WithLabelValues("error").Inc()
			r.Log.Warn("entitlement: auth-svc unavailable; keeping last known state", "org", org)
		}
	}
	accts, err := r.Store.ListExtAccountRefs(ctx, org)
	if err != nil {
		return
	}
	for _, a := range accts {
		d, err := r.Checker.Check(ctx, org, a.OwnerUserID, a.Provider)
		if err != nil {
			continue
		}
		reason := d.Reason
		if d.OK {
			reason = ""
		}
		if reason != a.PausedReason {
			if err := r.Store.SetExtPausedReason(ctx, org, a.ID, reason); err != nil {
				r.Log.Warn("entitlement: set paused reason failed", "account", a.ID)
			}
		}
	}
}

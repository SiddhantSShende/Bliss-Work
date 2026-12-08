// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

// Package entitle decides whether an external mailbox may be served RIGHT NOW, and
// keeps the facts that decision reads fresh.
//
// Entitlement is enforced where the work happens, not only at the API: the sync
// worker, the sender and every provider-touching request all ask the same Checker,
// because a background job has no JWT to carry the answer and an API check alone
// would leave a downgraded org's mailboxes syncing forever.
//
// Nothing in this package deletes data. An ineligible account is PAUSED; when the
// org is reinstated (plan restored, suspension lifted, member reactivated) it is
// eligible again on the next evaluation — no reconnect, no resync from scratch.
package entitle

import (
	"context"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/store"
)

// Reasons an account is paused. Machine codes; the UI localises them.
const (
	OwnerInactive        = "owner_inactive"
	OrgSuspended         = "org_suspended"
	PlanRequired         = "plan_required"
	EntitlementUnchecked = "entitlement_unverified"
)

// Decision is the answer for one account.
type Decision struct {
	OK     bool
	Reason string // set when !OK
}

// Checker evaluates eligibility.
type Checker struct {
	Store         *store.Store
	FreeProviders []string
	MaxPlanAge    time.Duration
	// Suspended consults the platform's org-suspension flag (Redis). It fails OPEN
	// on a Redis problem by design of the platform guard — a few minutes of extra
	// sync during a Redis blip is harmless, taking every org offline is not — and
	// the DB-recorded `suspended` from auth-svc is checked as a second, independent source.
	Suspended func(ctx context.Context, orgID string) bool
}

func (c *Checker) isFree(provider string) bool {
	free := c.FreeProviders
	if free == nil {
		free = []string{"microsoft"}
	}
	for _, f := range free {
		if strings.EqualFold(f, provider) {
			return true
		}
	}
	return false
}

func (c *Checker) maxAge() time.Duration {
	if c.MaxPlanAge <= 0 {
		return 24 * time.Hour
	}
	return c.MaxPlanAge
}

// Gate is the SQL-side counterpart used when claiming accounts.
func (c *Checker) Gate() store.ClaimGate {
	return store.ClaimGate{FreeProviders: c.FreeProviders, MaxPlanAge: c.maxAge()}
}

// Check evaluates one account. An error means the facts could not be read — callers
// must treat that as "not now", never as "eligible".
func (c *Checker) Check(ctx context.Context, orgID, ownerID, provider string) (Decision, error) {
	f, err := c.Store.GetExtEligibilityFacts(ctx, orgID, ownerID)
	if err != nil {
		return Decision{}, err
	}
	return c.Decide(ctx, orgID, provider, f), nil
}

// Decide is the pure part, separated so the rule table is testable on its own.
func (c *Checker) Decide(ctx context.Context, orgID, provider string, f store.ExtEligibilityFacts) Decision {
	switch {
	case !f.OwnerActive:
		return Decision{Reason: OwnerInactive}
	case f.Suspended || (c.Suspended != nil && c.Suspended(ctx, orgID)):
		return Decision{Reason: OrgSuspended}
	case c.isFree(provider):
		return Decision{OK: true}
	case !f.HavePlan || f.PlanAge > c.maxAge():
		return Decision{Reason: EntitlementUnchecked}
	case !strings.EqualFold(f.Plan, "enterprise"):
		return Decision{Reason: PlanRequired}
	}
	return Decision{OK: true}
}

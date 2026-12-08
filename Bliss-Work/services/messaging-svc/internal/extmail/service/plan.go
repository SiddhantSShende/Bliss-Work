package service

import (
	"context"
	"sync"
	"time"

	"github.com/task-board/messaging-svc/internal/extmail/entitle"
	"github.com/task-board/messaging-svc/internal/store"
)

const (
	planFresh = time.Minute     // a lookup is reused this long
	planStale = 24 * time.Hour  // on an auth-svc failure the last answer is trusted this long
	planAsk   = 4 * time.Second // budget for one on-demand lookup
)

// planCache is package-level (not a Service field) because Service is copied by value
// in places and must stay free of locks. Keyed by auth-svc URL + org id.
var planCache sync.Map

func planKey(s *Service, orgID string) string { return s.Auth.BaseURL + "|" + orgID }

type planEntry struct {
	plan string
	at   time.Time
}

// EffectivePlan is the plan an org's external-mail request is judged against.
//
// The JWT carries orgs.plan, which is retired ("free" for every org), so it cannot
// say whether an org is paid. When auth-svc is configured it is asked directly
// (cached for a minute, last answer kept through an outage up to 24 h, "free" if
// it has never answered), and the answer is recorded as the authoritative org
// state so the background workers agree with the API. Without auth-svc configured
// (development) the JWT claim is used as before.
func (s *Service) EffectivePlan(ctx context.Context, orgID, jwtPlan string) string {
	if s.Auth == nil || !s.Auth.Configured() {
		return jwtPlan
	}
	now := time.Now()
	if v, ok := planCache.Load(planKey(s, orgID)); ok {
		if e := v.(planEntry); now.Sub(e.at) < planFresh {
			return e.plan
		}
	}
	qctx, cancel := context.WithTimeout(ctx, planAsk)
	defer cancel()
	ent, err := s.Auth.Get(qctx, orgID)
	if err != nil {
		if v, ok := planCache.Load(planKey(s, orgID)); ok {
			if e := v.(planEntry); now.Sub(e.at) < planStale {
				return e.plan
			}
		}
		return "free"
	}
	plan := entitle.PlanFromEntitlement(ent)
	planCache.Store(planKey(s, orgID), planEntry{plan: plan, at: now})
	if s.Store != nil {
		if err := s.Store.UpsertExtOrgState(ctx, store.ExtOrgState{OrgID: orgID, Plan: plan, Suspended: ent.Suspended, Source: "auth-svc"}); err != nil && s.Log != nil {
			s.Log.Warn("entitlement: record failed", "org", orgID, "state", "auth_svc_plan", "err", err)
		}
	}
	return plan
}

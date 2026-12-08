// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

// Entitlement state for the background workers (0047_ext_mail_hardening.sql).

// ClaimGate narrows which accounts a worker may claim. It is applied IN SQL, so an
// ineligible account is never scheduled at all — claiming it just to release it
// would churn leases for every downgraded org on every poll.
type ClaimGate struct {
	// FreeProviders are served on every plan. Anything else needs plan "enterprise".
	FreeProviders []string
	// MaxPlanAge is how long a recorded plan stays trusted. Past it the plan is
	// "unverified" and plan-gated providers pause until auth-svc answers again
	// (fail closed on stale knowledge, not on a transient blip).
	MaxPlanAge time.Duration
}

func (g ClaimGate) free() []string {
	if g.FreeProviders == nil {
		return []string{"microsoft"}
	}
	return g.FreeProviders
}

func (g ClaimGate) age() time.Duration {
	if g.MaxPlanAge <= 0 {
		return 24 * time.Hour
	}
	return g.MaxPlanAge
}

// ExtOrgState is what is known about an org's entitlement.
type ExtOrgState struct {
	OrgID     string
	Plan      string
	Suspended bool
	Source    string // auth-svc | jwt
	CheckedAt time.Time
}

// UpsertExtOrgState records an org's plan/suspension.
//
// Precedence: auth-svc is authoritative. A JWT-sourced observation only SEEDS an
// org nobody has asked auth-svc about yet — a member's token can be minutes stale
// (it carries the plan at login), so it must never overwrite what auth-svc said
// (otherwise a downgraded org's last logged-in member would re-enable it).
func (s *Store) UpsertExtOrgState(ctx context.Context, st ExtOrgState) error {
	return s.withOrg(ctx, st.OrgID, func(tx pgx.Tx) error {
		if st.Source == "jwt" {
			_, err := tx.Exec(ctx, `
				INSERT INTO ext_mail_org_state (org_id, plan, suspended, source) VALUES ($1,$2,false,'jwt')
				ON CONFLICT (org_id) DO UPDATE SET plan = EXCLUDED.plan, checked_at = now(), updated_at = now()
				WHERE ext_mail_org_state.source = 'jwt'`, st.OrgID, st.Plan)
			return err
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO ext_mail_org_state (org_id, plan, suspended, source) VALUES ($1,$2,$3,'auth-svc')
			ON CONFLICT (org_id) DO UPDATE SET plan = EXCLUDED.plan, suspended = EXCLUDED.suspended,
				source = 'auth-svc', checked_at = now(), updated_at = now()`, st.OrgID, st.Plan, st.Suspended)
		return err
	})
}

// ExtEligibilityFacts is everything the eligibility decision reads from the DB.
type ExtEligibilityFacts struct {
	HavePlan    bool
	Plan        string
	PlanAge     time.Duration
	Suspended   bool
	OwnerActive bool // false only when the member is KNOWN to be deactivated/removed
}

// GetExtEligibilityFacts reads the org's recorded plan/suspension and the owner's
// membership state.
func (s *Store) GetExtEligibilityFacts(ctx context.Context, orgID, ownerID string) (ExtEligibilityFacts, error) {
	f := ExtEligibilityFacts{OwnerActive: true}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var checked time.Time
		err := tx.QueryRow(ctx, `SELECT plan, suspended, checked_at FROM ext_mail_org_state WHERE org_id = $1`, orgID).
			Scan(&f.Plan, &f.Suspended, &checked)
		switch {
		case err == nil:
			f.HavePlan = true
			f.PlanAge = time.Since(checked)
		case !errors.Is(err, pgx.ErrNoRows):
			return err
		}
		var active bool
		err = tx.QueryRow(ctx, `SELECT active FROM user_projection WHERE user_id = $1`, ownerID).Scan(&active)
		switch {
		case err == nil:
			f.OwnerActive = active
		case !errors.Is(err, pgx.ErrNoRows):
			return err
		}
		return nil
	})
	return f, err
}

// ExtOrgsWithAccounts lists orgs that have at least one external mailbox.
func (s *Store) ExtOrgsWithAccounts(ctx context.Context) ([]string, error) {
	var out []string
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT DISTINCT org_id::text FROM ext_mail_accounts`)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var o string
			if err := rows.Scan(&o); err != nil {
				return err
			}
			out = append(out, o)
		}
		return rows.Err()
	})
	return out, err
}

// ExtAccountRef is the minimum the revalidator needs about an account.
type ExtAccountRef struct{ ID, OwnerUserID, Provider, PausedReason string }

// ListExtAccountRefs returns an org's accounts.
func (s *Store) ListExtAccountRefs(ctx context.Context, orgID string) ([]ExtAccountRef, error) {
	var out []ExtAccountRef
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id, owner_user_id, provider, coalesce(paused_reason,'') FROM ext_mail_accounts`)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var a ExtAccountRef
			if err := rows.Scan(&a.ID, &a.OwnerUserID, &a.Provider, &a.PausedReason); err != nil {
				return err
			}
			out = append(out, a)
		}
		return rows.Err()
	})
	return out, err
}

// SetExtPausedReason records (or clears, with "") why an account is not being
// served. Purely informational: eligibility itself is always recomputed.
func (s *Store) SetExtPausedReason(ctx context.Context, orgID, accountID, reason string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET paused_reason = NULLIF($2,'') WHERE id = $1 AND paused_reason IS DISTINCT FROM NULLIF($2,'')`, accountID, reason)
		return err
	})
}

// WithBypassForTest runs raw statements under bypass-RLS. It exists so tests in
// OTHER packages can adjust scheduling columns the public API deliberately does not
// expose; it is not used by any production path.
func (s *Store) WithBypassForTest(ctx context.Context, fn func(exec func(string, ...any) error) error) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		return fn(func(sql string, args ...any) error {
			_, err := tx.Exec(ctx, sql, args...)
			return err
		})
	})
}

// ScanForTest runs one query under bypass-RLS and scans a single row. Test helper.
func (s *Store) ScanForTest(ctx context.Context, sql string, args []any, dest ...any) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error { return tx.QueryRow(ctx, sql, args...).Scan(dest...) })
}

package store

import (
	"context"
	"time"

	"github.com/jackc/pgx/v5"
)

// CallStint is one continuous stretch a person spent in a call (see migration
// 0045). LeftAt is nil while they are still in it.
type CallStint struct {
	ID        string
	CallID    string
	UserID    string
	OrgID     string // the participant's org
	CallOrgID string // the hosting org
	JoinedAt  time.Time
	LeftAt    *time.Time
	UpdatedAt time.Time
	Origin    string
}

// ListCallStints pages the stint ledger in (updated_at, id) order, strictly after
// the given cursor. It spans orgs on purpose — its one caller is telemetry-svc's
// internal sync, which attributes each stint to the PARTICIPANT's org — so it runs
// under withBypass, reserved for trusted internal endpoints. The cursor comes from
// request input but only ever selects WHERE a page starts; it cannot widen what is
// readable, and the bypass decision itself is not influenced by it.
func (s *Store) ListCallStints(ctx context.Context, afterUpdated time.Time, afterID string, limit int) ([]CallStint, error) {
	if limit <= 0 || limit > 1000 {
		limit = 500
	}
	var out []CallStint
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT id::text, call_id::text, user_id::text, org_id::text, call_org_id::text,
			       joined_at, left_at, updated_at, origin
			  FROM call_participant_stints
			 WHERE (updated_at, id) > ($1, $2::uuid)
			 ORDER BY updated_at, id
			 LIMIT $3`, afterUpdated, afterID, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var c CallStint
			if err := rows.Scan(&c.ID, &c.CallID, &c.UserID, &c.OrgID, &c.CallOrgID,
				&c.JoinedAt, &c.LeftAt, &c.UpdatedAt, &c.Origin); err != nil {
				return err
			}
			out = append(out, c)
		}
		return rows.Err()
	})
	return out, err
}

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
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// ExtAudit appends one audit row. Best-effort by design for the callers that use
// it after the fact: an audit-write failure is logged by the caller and must not
// turn a completed action into an error response.
func (s *Store) ExtAudit(ctx context.Context, orgID, userID, accountID, action, detail string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var acct *string
		if accountID != "" {
			acct = &accountID
		}
		_, err := tx.Exec(ctx, `INSERT INTO ext_mail_audit (id, org_id, user_id, account_id, action, detail)
			VALUES ($1,$2,$3,$4::uuid,$5,$6)`, uuid.Must(uuid.NewV7()).String(), orgID, userID, acct, action, nullIfEmpty(detail))
		return err
	})
}

// ExtAuditEntry is one row, for tests and the (admin) audit export.
type ExtAuditEntry struct {
	UserID, AccountID, Action, Detail string
	At                                time.Time
}

// ListExtAudit returns an org's newest audit rows.
func (s *Store) ListExtAudit(ctx context.Context, orgID string, limit int) ([]ExtAuditEntry, error) {
	var out []ExtAuditEntry
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT user_id, COALESCE(account_id::text,''), action, COALESCE(detail,''), created_at
			FROM ext_mail_audit ORDER BY created_at DESC, id DESC LIMIT $1`, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var e ExtAuditEntry
			if err := rows.Scan(&e.UserID, &e.AccountID, &e.Action, &e.Detail, &e.At); err != nil {
				return err
			}
			out = append(out, e)
		}
		return rows.Err()
	})
	return out, err
}

// PruneExtAudit drops audit rows older than keep (maintenance).
func (s *Store) PruneExtAudit(ctx context.Context, keep time.Duration) (int64, error) {
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_audit WHERE created_at < now() - $1::interval`, keep.String())
		n = tag.RowsAffected()
		return err
	})
	return n, err
}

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

	"github.com/jackc/pgx/v5"
)

// Storage quotas for mirrored external mail (0047_ext_mail_hardening.sql).
//
// The counters (ext_mail_org_usage, ext_mail_accounts.stored_bytes) are maintained
// by database TRIGGERS, so every way a message can appear or disappear — ingest,
// retention prune, folder reset, disconnect, org purge — is counted. Enforcement
// happens here: the ingest transaction first takes `FOR UPDATE` on the org's usage
// row, which SERIALISES concurrent ingests for one org, then checks each message
// against the limits before inserting it. Check and insert are therefore one atomic
// step per org and the limit cannot be overshot, however many workers race.

// ExtQuota bounds what one org / one account may mirror. Zero means unlimited.
type ExtQuota struct {
	OrgBytes     int64
	AccountBytes int64
}

// Quota scopes reported when ingest stops.
const (
	QuotaOrg     = "org"
	QuotaAccount = "account"
)

// ExtIngestResult is what UpsertExtMessagesQuota did.
type ExtIngestResult struct {
	Inserted int
	// Stopped is "" when the whole batch was taken, else the scope whose limit was
	// reached (QuotaOrg / QuotaAccount). The remaining messages were NOT stored.
	Stopped string
}

// ExtUsage is an org's current mirror size.
type ExtUsage struct {
	StoredBytes  int64 `json:"storedBytes"`
	MessageCount int64 `json:"messageCount"`
	StagedBytes  int64 `json:"stagedBytes"`
}

// GetExtUsage reads an org's usage counters.
func (s *Store) GetExtUsage(ctx context.Context, orgID string) (ExtUsage, error) {
	var u ExtUsage
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `SELECT stored_bytes, message_count, staged_bytes FROM ext_mail_org_usage WHERE org_id = $1`, orgID).
			Scan(&u.StoredBytes, &u.MessageCount, &u.StagedBytes)
		if err == pgx.ErrNoRows {
			return nil
		}
		return err
	})
	return u, err
}

// lockOrgUsage ensures the org's usage row exists and takes it FOR UPDATE.
func lockOrgUsage(ctx context.Context, tx pgx.Tx, orgID string) (stored, staged int64, err error) {
	if _, err = tx.Exec(ctx, `INSERT INTO ext_mail_org_usage (org_id) VALUES ($1) ON CONFLICT DO NOTHING`, orgID); err != nil {
		return
	}
	err = tx.QueryRow(ctx, `SELECT stored_bytes, staged_bytes FROM ext_mail_org_usage WHERE org_id = $1 FOR UPDATE`, orgID).Scan(&stored, &staged)
	return
}

// ExtMessageStoredBytes mirrors ext_mail_msg_bytes() in SQL: what a message will
// count as once stored. Kept in step by a test that compares it with the database.
func ExtMessageStoredBytes(encrypted ...[]byte) int64 {
	n := int64(400)
	for _, b := range encrypted {
		n += int64(len(b))
	}
	return n
}

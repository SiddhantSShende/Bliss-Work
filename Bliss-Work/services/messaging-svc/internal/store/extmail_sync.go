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
	"crypto/sha256"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// The sync worker's view of external mail. Everything here is a trusted
// service-internal path: ClaimExtAccounts runs under bypass-RLS (it must scan
// every org's due accounts), and every OTHER function takes the org explicitly
// and runs org-scoped, so RLS still applies to every row it touches.

// ExtFolder is one mirrored (or known) provider folder.
type ExtFolder struct {
	ID            string
	Name          string
	Role          string
	Mirrored      bool
	UIDValidity   int64 // 0 = never synced
	HighestUID    int64
	HighestModSeq int64
}

// defaultMirrored: folders worth keeping a local copy of. Junk is deliberately
// off (spam is not something to ingest), and 'all' would duplicate every message.
func defaultMirrored(role string) bool {
	switch role {
	case "inbox", "sent", "archive", "trash", "drafts":
		return true
	}
	return false
}

func extFolderHash(accountID, name string) []byte {
	h := sha256.New()
	h.Write([]byte(accountID))
	h.Write([]byte{0})
	h.Write([]byte(name))
	return h.Sum(nil)
}

// UpsertExtFolder records a folder the provider lists. An existing row keeps its
// mirrored flag (a later per-folder user choice must survive a re-list) but
// takes the latest role.
func (s *Store) UpsertExtFolder(ctx context.Context, orgID, accountID, name, role string) (*ExtFolder, error) {
	var f ExtFolder
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		enc, err := s.crypto.Encrypt(ctx, tx, orgID, name)
		if err != nil {
			return err
		}
		return tx.QueryRow(ctx, `
			INSERT INTO ext_mail_folders (id, org_id, account_id, remote_name_enc, remote_name_hash, role, mirrored)
			VALUES ($1,$2,$3,$4,$5,$6,$7)
			ON CONFLICT (account_id, remote_name_hash) DO UPDATE SET role = EXCLUDED.role
			RETURNING id, role, mirrored, COALESCE(uidvalidity,0), highest_uid, COALESCE(highest_modseq,0)`,
			uuid.Must(uuid.NewV7()).String(), orgID, accountID, enc, extFolderHash(accountID, name), role, defaultMirrored(role)).
			Scan(&f.ID, &f.Role, &f.Mirrored, &f.UIDValidity, &f.HighestUID, &f.HighestModSeq)
	})
	if err != nil {
		return nil, err
	}
	f.Name = name
	return &f, nil
}

// ExtFolderState is what a folder sync records on success.
type ExtFolderState struct {
	UIDValidity, HighestUID, HighestModSeq int64
	Err                                    string // machine code; "" on success
}

// SetExtFolderState records a folder's sync position.
func (s *Store) SetExtFolderState(ctx context.Context, orgID, folderID string, st ExtFolderState) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var errp *string
		if st.Err != "" {
			errp = &st.Err
		}
		_, err := tx.Exec(ctx, `
			UPDATE ext_mail_folders SET uidvalidity = $2, highest_uid = $3, highest_modseq = NULLIF($4,0),
				last_synced_at = now(), last_error = $5 WHERE id = $1`,
			folderID, st.UIDValidity, st.HighestUID, st.HighestModSeq, errp)
		return err
	})
}

// ResetExtFolder discards a folder's local mirror. Called when the provider
// reports a different UIDVALIDITY: every stored UID now names a different (or no)
// message, so keeping any of them would attach the wrong body to the wrong UID.
func (s *Store) ResetExtFolder(ctx context.Context, orgID, folderID string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `DELETE FROM ext_mail_attachments WHERE message_id IN
			(SELECT id FROM ext_mail_messages WHERE folder_id = $1)`, folderID); err != nil {
			return err
		}
		if _, err := tx.Exec(ctx, `DELETE FROM ext_mail_messages WHERE folder_id = $1`, folderID); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `UPDATE ext_mail_folders SET uidvalidity = NULL, highest_uid = 0, highest_modseq = NULL WHERE id = $1`, folderID)
		return err
	})
}

// ExtFlags are the provider-owned booleans.
type ExtFlags struct{ Read, Starred, Answered, Draft bool }

// ExtLocalUIDs returns what the folder already holds (for the given UIDVALIDITY)
// with flags, restricted to messages received on/after `after` — older rows may
// have been pruned or sit outside the window the server search covers, so they
// must not be mistaken for server-side deletions.
func (s *Store) ExtLocalUIDs(ctx context.Context, orgID, folderID string, validity int64, after time.Time) (map[uint32]ExtFlags, error) {
	out := map[uint32]ExtFlags{}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT uid, is_read, is_starred, is_answered, is_draft FROM ext_mail_messages
			WHERE folder_id = $1 AND uidvalidity = $2 AND received_at >= $3`, folderID, validity, after)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var uid int64
			var f ExtFlags
			if err := rows.Scan(&uid, &f.Read, &f.Starred, &f.Answered, &f.Draft); err != nil {
				return err
			}
			out[uint32(uid)] = f
		}
		return rows.Err()
	})
	return out, err
}

// ExtAddr is a mailbox in a stored address list.
type ExtAddr struct {
	Name    string `json:"name"`
	Address string `json:"address"`
}

// ExtAttachmentIn is attachment METADATA. Bytes are never stored.
type ExtAttachmentIn struct {
	PartPath    string
	Filename    string
	ContentType string
	ContentID   string
	Encoding    string
	Size        int64
	Inline      bool
}

// ExtMessageIn is one parsed message ready to store.
type ExtMessageIn struct {
	UID, UIDValidity uint32
	RFCMessageID     string
	InReplyTo        string
	FromAddr         string
	FromName         string
	To, Cc           []ExtAddr
	Subject          string
	Snippet          string
	BodyText         string
	BodyHTML         string // already sanitised
	BodyState        string // full | headers_only | failed
	ReceivedAt       time.Time
	Size             int64
	Flags            ExtFlags
	Attachments      []ExtAttachmentIn
}

// UpsertExtMessages stores a batch idempotently. Re-ingesting a message (a retry
// after a crash, an overlapping sync) updates its flags and nothing else — no
// duplicate row, no rewrite of the body. Returns how many rows were new.
func (s *Store) UpsertExtMessages(ctx context.Context, orgID, accountID, ownerID, folderID string, msgs []ExtMessageIn) (int, error) {
	r, err := s.UpsertExtMessagesQuota(ctx, orgID, accountID, ownerID, folderID, msgs, ExtQuota{})
	return r.Inserted, err
}

// UpsertExtMessagesQuota is UpsertExtMessages with storage quotas enforced
// atomically (see extmail_quota.go). When a limit is reached the remaining messages
// of the batch are left out and Stopped names the scope.
func (s *Store) UpsertExtMessagesQuota(ctx context.Context, orgID, accountID, ownerID, folderID string, msgs []ExtMessageIn, q ExtQuota) (ExtIngestResult, error) {
	res := ExtIngestResult{}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		orgStored, _, err := lockOrgUsage(ctx, tx, orgID)
		if err != nil {
			return err
		}
		var acctStored int64
		if err := tx.QueryRow(ctx, `SELECT stored_bytes FROM ext_mail_accounts WHERE id = $1`, accountID).Scan(&acctStored); err != nil {
			return err
		}
		for _, m := range msgs {
			enc := func(v string) ([]byte, error) {
				if v == "" {
					return nil, nil
				}
				return s.crypto.Encrypt(ctx, tx, orgID, v)
			}
			var fromEnc, nameEnc, toEnc, ccEnc, subjEnc, snipEnc, textEnc, htmlEnc []byte
			var err error
			toJSON, _ := json.Marshal(m.To)
			ccJSON, _ := json.Marshal(m.Cc)
			for _, p := range []struct {
				dst *[]byte
				v   string
			}{{&fromEnc, m.FromAddr}, {&nameEnc, m.FromName}, {&toEnc, string(toJSON)}, {&ccEnc, string(ccJSON)},
				{&subjEnc, m.Subject}, {&snipEnc, m.Snippet}, {&textEnc, m.BodyText}, {&htmlEnc, m.BodyHTML}} {
				if *p.dst, err = enc(p.v); err != nil {
					return err
				}
			}
			need := ExtMessageStoredBytes(fromEnc, nameEnc, toEnc, ccEnc, subjEnc, snipEnc, textEnc, htmlEnc)
			if q.OrgBytes > 0 && orgStored+need > q.OrgBytes {
				res.Stopped = QuotaOrg
				return nil
			}
			if q.AccountBytes > 0 && acctStored+need > q.AccountBytes {
				res.Stopped = QuotaAccount
				return nil
			}
			var id string
			var isNew bool
			err = tx.QueryRow(ctx, `
				INSERT INTO ext_mail_messages (id, org_id, account_id, folder_id, owner_user_id, uid, uidvalidity,
					rfc_message_id, in_reply_to, from_addr_enc, from_name_enc, to_enc, cc_enc, subject_enc, snippet_enc,
					body_text_enc, body_html_enc, body_state, received_at, size_bytes,
					is_read, is_starred, is_answered, is_draft, has_attachments)
				VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25)
				ON CONFLICT (folder_id, uidvalidity, uid) DO UPDATE SET
					is_read = EXCLUDED.is_read, is_starred = EXCLUDED.is_starred,
					is_answered = EXCLUDED.is_answered, is_draft = EXCLUDED.is_draft, updated_at = now()
				RETURNING id, (xmax = 0)`,
				uuid.Must(uuid.NewV7()).String(), orgID, accountID, folderID, ownerID, int64(m.UID), int64(m.UIDValidity),
				nullIfEmpty(pgText(m.RFCMessageID)), nullIfEmpty(pgText(m.InReplyTo)), fromEnc, nameEnc, toEnc, ccEnc, subjEnc, snipEnc,
				textEnc, htmlEnc, m.BodyState, m.ReceivedAt, m.Size,
				m.Flags.Read, m.Flags.Starred, m.Flags.Answered, m.Flags.Draft, len(m.Attachments) > 0).Scan(&id, &isNew)
			if err != nil {
				return err
			}
			if !isNew {
				continue
			}
			res.Inserted++
			orgStored += need
			acctStored += need
			for _, a := range m.Attachments {
				nameEnc, err := s.crypto.Encrypt(ctx, tx, orgID, a.Filename)
				if err != nil {
					return err
				}
				if _, err := tx.Exec(ctx, `
					INSERT INTO ext_mail_attachments (id, org_id, message_id, part_path, filename_enc, content_type,
						content_id, encoding, size_bytes, is_inline)
					VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT (message_id, part_path) DO NOTHING`,
					uuid.Must(uuid.NewV7()).String(), orgID, id, a.PartPath, nameEnc, pgText(a.ContentType),
					nullIfEmpty(pgText(a.ContentID)), pgText(a.Encoding), a.Size, a.Inline); err != nil {
					return err
				}
			}
		}
		return nil
	})
	return res, err
}

func nullIfEmpty(s string) *string {
	if s == "" {
		return nil
	}
	return &s
}

// pgText makes an arbitrary (possibly hostile) string storable in a Postgres
// text column: NUL and invalid UTF-8 are what the database rejects.
func pgText(s string) string {
	return strings.ReplaceAll(strings.ToValidUTF8(s, "\uFFFD"), "\x00", "")
}

// UpdateExtFlags applies provider-side flag changes to stored messages.
func (s *Store) UpdateExtFlags(ctx context.Context, orgID, folderID string, validity int64, updates map[uint32]ExtFlags) error {
	if len(updates) == 0 {
		return nil
	}
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		for uid, f := range updates {
			if _, err := tx.Exec(ctx, `UPDATE ext_mail_messages SET is_read=$4, is_starred=$5, is_answered=$6, is_draft=$7, updated_at=now()
				WHERE folder_id=$1 AND uidvalidity=$2 AND uid=$3`, folderID, validity, int64(uid), f.Read, f.Starred, f.Answered, f.Draft); err != nil {
				return err
			}
		}
		return nil
	})
}

// DeleteExtMessages removes LOCAL copies of messages the provider no longer has.
func (s *Store) DeleteExtMessages(ctx context.Context, orgID, folderID string, validity int64, uids []uint32) (int, error) {
	if len(uids) == 0 {
		return 0, nil
	}
	ids := make([]int64, len(uids))
	for i, u := range uids {
		ids[i] = int64(u)
	}
	n := 0
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `DELETE FROM ext_mail_attachments WHERE message_id IN
			(SELECT id FROM ext_mail_messages WHERE folder_id=$1 AND uidvalidity=$2 AND uid = ANY($3))`, folderID, validity, ids); err != nil {
			return err
		}
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_messages WHERE folder_id=$1 AND uidvalidity=$2 AND uid = ANY($3)`, folderID, validity, ids)
		n = int(tag.RowsAffected())
		return err
	})
	return n, err
}

// PruneExtMessages enforces retention on the LOCAL mirror only. It issues no
// provider command: a message aging out of our window stays in the member's real
// mailbox exactly where it was.
func (s *Store) PruneExtMessages(ctx context.Context, orgID, accountID string, cutoff time.Time) (int, error) {
	n := 0
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `DELETE FROM ext_mail_attachments WHERE message_id IN
			(SELECT id FROM ext_mail_messages WHERE account_id=$1 AND received_at < $2)`, accountID, cutoff); err != nil {
			return err
		}
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_messages WHERE account_id=$1 AND received_at < $2`, accountID, cutoff)
		n = int(tag.RowsAffected())
		return err
	})
	return n, err
}

// ── claiming and finishing ───────────────────────────────────────────────────

// ClaimExtAccounts leases up to n due accounts to workerID. FOR UPDATE SKIP
// LOCKED makes concurrent workers (and replicas) take disjoint sets; the lease
// expiry recovers an account whose worker died mid-sync.
func (s *Store) ClaimExtAccounts(ctx context.Context, workerID string, n int, lease time.Duration, gate ClaimGate) ([]ExtAccountWork, error) {
	type raw struct {
		work               ExtAccountWork
		userEnc, secretEnc []byte
		emailEnc, nameEnc  []byte
		connID             *string
	}
	var claimed []raw
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			UPDATE ext_mail_accounts a SET lease_owner = $1, lease_until = now() + $2::interval, last_sync_at = now()
			WHERE a.id IN (
				SELECT id FROM ext_mail_accounts
				WHERE sync_enabled AND status = 'active' AND next_sync_at <= now()
				  AND (lease_until IS NULL OR lease_until < now())
				  -- A deactivated or removed member's mailbox is not synced: their
				  -- refresh token / password must not keep working after offboarding.
				  AND NOT EXISTS (SELECT 1 FROM user_projection u WHERE u.user_id = ext_mail_accounts.owner_user_id AND NOT u.active)
				  -- Entitlement. A suspended org is never scheduled. A plan-gated provider
				  -- needs a RECENT record of plan 'enterprise'; no record, or one older than
				  -- MaxPlanAge, is "unverified" and pauses it (fail closed). Free providers
				  -- are served on every plan. Nothing is deleted either way.
				  AND NOT EXISTS (SELECT 1 FROM ext_mail_org_state st WHERE st.org_id = ext_mail_accounts.org_id AND st.suspended)
				  AND (provider = ANY($4::text[]) OR EXISTS (
				        SELECT 1 FROM ext_mail_org_state st WHERE st.org_id = ext_mail_accounts.org_id
				           AND st.plan = 'enterprise' AND st.checked_at > now() - $5::interval))
				ORDER BY next_sync_at LIMIT $3 FOR UPDATE SKIP LOCKED)
			RETURNING a.id, a.org_id, a.owner_user_id, a.provider, a.auth_kind,
				a.email_enc, a.display_name_enc, a.username_enc, a.secret_enc,
				a.imap_host, a.imap_port, a.imap_security, a.smtp_host, a.smtp_port, a.smtp_security,
				a.retention_days, a.consecutive_failures`,
			workerID, lease.String(), n, gate.free(), gate.age().String())
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r raw
			w := &r.work
			if err := rows.Scan(&w.ID, &w.OrgID, &w.OwnerUserID, &w.Provider, &w.AuthKind,
				&r.emailEnc, &r.nameEnc, &r.userEnc, &r.secretEnc,
				&w.IMAPHost, &w.IMAPPort, &w.IMAPSecurity, &w.SMTPHost, &w.SMTPPort, &w.SMTPSecurity,
				&w.RetentionDays, &w.ConsecutiveFailures); err != nil {
				return err
			}
			claimed = append(claimed, r)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	out := make([]ExtAccountWork, 0, len(claimed))
	for _, r := range claimed {
		w := r.work
		w.Status, w.SyncEnabled = "active", true
		derr := s.withOrg(ctx, w.OrgID, func(tx pgx.Tx) error {
			var e error
			if w.Username, e = s.crypto.Decrypt(ctx, tx, w.OrgID, r.userEnc); e != nil {
				return e
			}
			if w.Email, e = s.decryptTx(ctx, tx, w.OrgID, r.emailEnc); e != nil {
				return e
			}
			w.Secret, e = s.crypto.Decrypt(ctx, tx, w.OrgID, r.secretEnc)
			return e
		})
		if derr != nil {
			// A shredded org, or a corrupt column. Park the account rather than
			// retry a decrypt that cannot succeed.
			ferr := s.FinishExtAccount(ctx, w, workerID, ExtSyncResult{Status: "error", Detail: "decrypt_failed"})
			logClaimDecryptFailure("ext_mail_account", w.ID, w.OrgID, derr, ferr)
			continue
		}
		out = append(out, w)
	}
	return out, nil
}

func (s *Store) decryptTx(ctx context.Context, tx pgx.Tx, orgID string, b []byte) (string, error) {
	if len(b) == 0 {
		return "", nil
	}
	return s.crypto.Decrypt(ctx, tx, orgID, b)
}

// ExtSyncResult is how a sync attempt ended.
type ExtSyncResult struct {
	// Status is the account status to record: "active" (including after a
	// transient failure that will be retried), "needs_reauth" or "error".
	Status string
	Detail string        // machine code
	OK     bool          // a clean pass: resets the failure counter
	Retry  time.Duration // delay before the next attempt (active accounts)
	// PausedReason is set when the pass did not run (or was stopped) because the
	// account is not entitled right now. It is not a failure: the failure counter
	// and the account's status are left alone, and the reason clears itself the next
	// time a pass completes.
	PausedReason string
}

// ErrExtLeaseLost is returned when another worker has taken the account since we
// claimed it; our result must not overwrite theirs.
var ErrExtLeaseLost = errors.New("lease lost")

// FinishExtAccount releases the lease and records the outcome. Fenced on
// lease_owner so a worker that overran its lease cannot clobber the state a
// successor wrote.
func (s *Store) FinishExtAccount(ctx context.Context, a ExtAccountWork, workerID string, res ExtSyncResult) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		retry := res.Retry
		if retry <= 0 {
			retry = time.Minute
		}
		var detail *string
		if res.Detail != "" {
			detail = &res.Detail
		}
		tag, err := tx.Exec(ctx, `
			UPDATE ext_mail_accounts SET
				lease_owner = NULL, lease_until = NULL,
				status = $3, status_detail = $4,
				paused_reason = NULLIF($7,''),
				consecutive_failures = CASE WHEN $5 THEN 0 WHEN $7 <> '' THEN consecutive_failures ELSE consecutive_failures + 1 END,
				last_success_at = CASE WHEN $5 THEN now() ELSE last_success_at END,
				next_sync_at = now() + $6::interval, updated_at = now()
			WHERE id = $1 AND lease_owner = $2`,
			a.ID, workerID, res.Status, detail, res.OK, retry.String(), res.PausedReason)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrExtLeaseLost
		}
		return nil
	})
}

// ExtendExtLease pushes a running sync's lease out (heartbeat).
func (s *Store) ExtendExtLease(ctx context.Context, accountID, workerID string, lease time.Duration) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE ext_mail_accounts SET lease_until = now() + $3::interval
			WHERE id = $1 AND lease_owner = $2`, accountID, workerID, lease.String())
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrExtLeaseLost
		}
		return nil
	})
}

// StartExtSyncRun / FinishExtSyncRun keep the sync history.
func (s *Store) StartExtSyncRun(ctx context.Context, orgID, accountID string) (string, error) {
	id := uuid.Must(uuid.NewV7()).String()
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `INSERT INTO ext_mail_sync_runs (id, org_id, account_id) VALUES ($1,$2,$3)`, id, orgID, accountID)
		return err
	})
	return id, err
}

// ExtSyncCounts summarises a run.
type ExtSyncCounts struct {
	New, Updated, Removed int
	OverQuota             bool   // the account hit its message-count cap during this pass
	QuotaScope            string // QuotaOrg / QuotaAccount when a byte quota stopped ingest
}

// CountExtMessages is how many messages an account currently mirrors.
func (s *Store) CountExtMessages(ctx context.Context, orgID, accountID string) (int, error) {
	var n int
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FROM ext_mail_messages WHERE account_id = $1`, accountID).Scan(&n)
	})
	return n, err
}

func (s *Store) FinishExtSyncRun(ctx context.Context, orgID, runID, outcome, errCode string, c ExtSyncCounts) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_sync_runs SET finished_at = now(), outcome = $2, error_code = $3,
			new_count = $4, updated_count = $5, removed_count = $6 WHERE id = $1`,
			runID, outcome, nullIfEmpty(errCode), c.New, c.Updated, c.Removed)
		return err
	})
}

// PruneExtSyncRuns drops history older than keep, across all orgs (maintenance).
func (s *Store) PruneExtSyncRuns(ctx context.Context, keep time.Duration) (int64, error) {
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_sync_runs WHERE started_at < now() - $1::interval`, keep.String())
		n = tag.RowsAffected()
		return err
	})
	return n, err
}

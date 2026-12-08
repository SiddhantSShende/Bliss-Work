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
	"errors"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// Outgoing attachments, staged between upload and queue (0047_ext_mail_hardening.sql).
//
// Bytes are held ENCRYPTED in the table under the org DEK — secure temporary storage
// that dies with its row (and with the org). A rejected upload keeps a row (hash +
// verdict, for the audit trail) but never any bytes.

// StagedAttachmentTTL is how long an upload may wait to be attached to a message.
const StagedAttachmentTTL = 24 * time.Hour

// MaxStagedPerMessage bounds how many files one message may carry.
const MaxStagedPerMessage = 10

// Errors specific to staging.
var (
	ErrStagedQuota   = errors.New("attachment storage quota reached")
	ErrStagedGone    = errors.New("an attachment is no longer available")
	ErrStagedTooMany = errors.New("too many attachments")
)

// StagedAttachment is what the API shows about a staged file.
type StagedAttachment struct {
	ID          string `json:"id"`
	AccountID   string `json:"accountId"`
	Filename    string `json:"filename"`
	ContentType string `json:"contentType"`
	Size        int64  `json:"size"`
}

// StageInput is one validated, scanned upload.
type StageInput struct {
	OrgID, UserID, AccountID string
	Filename, ContentType    string
	Data                     []byte
	// MaxOrgStaged bounds the org's total staged bytes (0 = unlimited).
	MaxOrgStaged int64
}

// StageExtAttachment stores a CLEAN upload. The quota check and the insert are one
// transaction under the org's usage row lock, so concurrent uploads cannot overshoot.
func (s *Store) StageExtAttachment(ctx context.Context, in StageInput) (*StagedAttachment, error) {
	id := uuid.Must(uuid.NewV7()).String()
	sum := sha256.Sum256(in.Data)
	err := s.withOrg(ctx, in.OrgID, func(tx pgx.Tx) error {
		_, staged, err := lockOrgUsage(ctx, tx, in.OrgID)
		if err != nil {
			return err
		}
		if in.MaxOrgStaged > 0 && staged+int64(len(in.Data)) > in.MaxOrgStaged {
			return ErrStagedQuota
		}
		var owner string
		if err := tx.QueryRow(ctx, `SELECT owner_user_id FROM ext_mail_accounts WHERE id = $1`, in.AccountID).Scan(&owner); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		if owner != in.UserID {
			return ErrNotFound
		}
		name, err := s.crypto.Encrypt(ctx, tx, in.OrgID, in.Filename)
		if err != nil {
			return err
		}
		data, err := s.crypto.Encrypt(ctx, tx, in.OrgID, string(in.Data))
		if err != nil {
			return err
		}
		_, err = tx.Exec(ctx, `INSERT INTO ext_mail_staged_attachments
			(id, org_id, owner_user_id, account_id, filename_enc, content_type, size_bytes, sha256, bytes_enc, state, verdict, expires_at)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'staged','clean', now() + $10::interval)`,
			id, in.OrgID, in.UserID, in.AccountID, name, pgText(in.ContentType), int64(len(in.Data)), sum[:], data, StagedAttachmentTTL.String())
		return err
	})
	if err != nil {
		return nil, err
	}
	return &StagedAttachment{ID: id, AccountID: in.AccountID, Filename: in.Filename, ContentType: in.ContentType, Size: int64(len(in.Data))}, nil
}

// RecordRejectedExtAttachment keeps the audit trail of an upload that was refused:
// who, what hash, what verdict. No bytes, no filename content beyond the encrypted name.
func (s *Store) RecordRejectedExtAttachment(ctx context.Context, orgID, userID, accountID, filename, contentType string, size int64, sha []byte, verdict, scanner string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		name, err := s.crypto.Encrypt(ctx, tx, orgID, filename)
		if err != nil {
			return err
		}
		_, err = tx.Exec(ctx, `INSERT INTO ext_mail_staged_attachments
			(id, org_id, owner_user_id, account_id, filename_enc, content_type, size_bytes, sha256, state, verdict, scanner, expires_at)
			VALUES ($1,$2,$3,$4::uuid,$5,$6,$7,$8,'rejected',$9,NULLIF($10,''), now() + interval '30 days')`,
			uuid.Must(uuid.NewV7()).String(), orgID, userID, accountID, name, pgText(contentType), size, sha, verdict, scanner)
		return err
	})
}

// StagedFile is a staged attachment with its bytes, for composing a message.
type StagedFile struct {
	ID          string
	Filename    string
	ContentType string
	Data        []byte
	SHA256      []byte
}

// LoadStagedForSend reads the caller's staged files for one account, in the order
// asked. It does NOT consume them (the queue transaction does); every file must be
// the caller's, for this account, still staged and unexpired.
func (s *Store) LoadStagedForSend(ctx context.Context, orgID, userID, accountID string, ids []string) ([]StagedFile, error) {
	if len(ids) > MaxStagedPerMessage {
		return nil, ErrStagedTooMany
	}
	byID := map[string]*StagedFile{}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id, filename_enc, content_type, sha256, bytes_enc FROM ext_mail_staged_attachments
			WHERE id = ANY($1::uuid[]) AND owner_user_id = $2 AND account_id = $3 AND state = 'staged' AND expires_at > now()`, ids, userID, accountID)
		if err != nil {
			return err
		}
		type raw struct {
			f         StagedFile
			name, enc []byte
		}
		var rs []raw
		for rows.Next() {
			var r raw
			if err := rows.Scan(&r.f.ID, &r.name, &r.f.ContentType, &r.f.SHA256, &r.enc); err != nil {
				rows.Close()
				return err
			}
			rs = append(rs, r)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}
		for i := range rs {
			n, err := s.crypto.Decrypt(ctx, tx, orgID, rs[i].name)
			if err != nil {
				return err
			}
			d, err := s.crypto.Decrypt(ctx, tx, orgID, rs[i].enc)
			if err != nil {
				return err
			}
			rs[i].f.Filename, rs[i].f.Data = n, []byte(d)
			byID[rs[i].f.ID] = &rs[i].f
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	out := make([]StagedFile, 0, len(ids))
	for _, id := range ids {
		f, ok := byID[id]
		if !ok {
			return nil, ErrStagedGone
		}
		out = append(out, *f)
		delete(byID, id) // the same id twice is refused below by the count check
	}
	if len(out) != len(ids) {
		return nil, ErrStagedGone
	}
	return out, nil
}

// DeleteStagedExtAttachment removes one of the caller's staged files.
func (s *Store) DeleteStagedExtAttachment(ctx context.Context, orgID, userID, id string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_staged_attachments WHERE id = $1 AND owner_user_id = $2 AND state = 'staged'`, id, userID)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNotFound
		}
		return nil
	})
}

// ReapStagedExtAttachments deletes expired uploads (their bytes go with the row) and
// ages out the audit rows of used/rejected ones. Returns how many staged files expired.
func (s *Store) ReapStagedExtAttachments(ctx context.Context) (int64, error) {
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_staged_attachments WHERE state = 'staged' AND expires_at < now()`)
		if err != nil {
			return err
		}
		n = tag.RowsAffected()
		_, err = tx.Exec(ctx, `DELETE FROM ext_mail_staged_attachments WHERE state IN ('used','rejected') AND created_at < now() - interval '30 days'`)
		return err
	})
	return n, err
}

// CountPendingExtOutgoingBytes is how many message bytes a member has waiting in the queue.
func (s *Store) CountPendingExtOutgoingBytes(ctx context.Context, orgID, userID string) (int64, error) {
	var n int64
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT coalesce(sum(size_bytes),0) FROM ext_mail_outgoing WHERE owner_user_id = $1 AND status IN ('queued','sending','held','ambiguous')`, userID).Scan(&n)
	})
	return n, err
}

// FindExtOutgoingByKey returns an existing queued send for an idempotency key.
func (s *Store) FindExtOutgoingByKey(ctx context.Context, orgID, userID, accountID, key string) (string, bool, error) {
	var id string
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT id FROM ext_mail_outgoing WHERE account_id = $1 AND idempotency_key = $2 AND owner_user_id = $3`, accountID, key, userID).Scan(&id)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return "", false, nil
	}
	return id, err == nil, err
}

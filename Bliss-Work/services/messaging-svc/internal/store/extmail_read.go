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
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
)

// Reading external mail. Every query is scoped by owner_user_id as well as by the
// org GUC: RLS separates organisations, ownership separates members.

// ExtSource is the classification every unified-API row carries. It is derived
// from WHICH TABLE a row was read from, never from inspecting its addresses.
const (
	SourceInternal = "INTERNAL"
	SourceExternal = "EXTERNAL"
)

// ExtMessageSummary is one row of a listing.
type ExtMessageSummary struct {
	ID             string    `json:"id"`
	Source         string    `json:"source"` // always EXTERNAL here
	AccountID      string    `json:"accountId"`
	AccountEmail   string    `json:"accountEmail,omitempty"`
	FolderRole     string    `json:"folder"`
	From           ExtAddr   `json:"from"`
	Subject        string    `json:"subject"`
	Snippet        string    `json:"snippet"`
	ReceivedAt     time.Time `json:"receivedAt"`
	IsRead         bool      `json:"isRead"`
	IsStarred      bool      `json:"isStarred"`
	HasAttachments bool      `json:"hasAttachments"`
}

// ExtAttachmentDTO is attachment metadata; the bytes are fetched on demand.
type ExtAttachmentDTO struct {
	ID          string `json:"id"`
	Filename    string `json:"filename"`
	ContentType string `json:"contentType"`
	ContentID   string `json:"contentId,omitempty"`
	Size        int64  `json:"size"`
	Inline      bool   `json:"inline"`
	// Verdict is the last download-time inspection result. "unscanned" means no
	// scanner has examined it — never a claim that it is safe.
	Verdict string `json:"verdict"`
}

// ExtMessageDetail is one opened message.
type ExtMessageDetail struct {
	ExtMessageSummary
	To          []ExtAddr          `json:"to"`
	Cc          []ExtAddr          `json:"cc"`
	BodyText    string             `json:"bodyText"`
	BodyHTML    string             `json:"bodyHtml"` // sanitised at ingest
	BodyState   string             `json:"bodyState"`
	RFCID       string             `json:"messageId,omitempty"`
	InReplyTo   string             `json:"inReplyTo,omitempty"`
	IsAnswered  bool               `json:"isAnswered"`
	Attachments []ExtAttachmentDTO `json:"attachments"`
}

// ExtCursor is a keyset position: strictly older than (At, ID).
type ExtCursor struct {
	At time.Time `json:"at"`
	ID string    `json:"id"`
}

// ExtListFilter narrows a listing.
type ExtListFilter struct {
	Folder     string // inbox|sent|drafts|archive|trash; "" = every mirrored role except trash
	AccountID  string
	UnreadOnly bool
	Query      string // substring over subject, sender and snippet
}

// MaxExtSearchScan bounds how many rows a text search will decrypt per request.
// Content is encrypted, so SQL cannot match it; a search is a bounded scan of the
// newest mirrored mail, and the cursor lets the client continue.
const MaxExtSearchScan = 3000

type extListRow struct {
	ExtMessageSummary
	fromEnc, nameEnc, subjEnc, snipEnc []byte
	acctEmailEnc                       []byte
	at                                 time.Time
}

// ListExtMessages returns up to limit messages newest-first, plus the cursor for
// the next page (nil when exhausted).
func (s *Store) ListExtMessages(ctx context.Context, orgID, userID string, f ExtListFilter, cur *ExtCursor, limit int) ([]ExtMessageSummary, *ExtCursor, error) {
	if limit <= 0 || limit > 100 {
		limit = 50
	}
	q := strings.ToLower(strings.TrimSpace(f.Query))
	var out []ExtMessageSummary
	var next *ExtCursor
	scanned := 0
	position := cur

	for {
		batch := limit
		if q != "" {
			batch = 200
		}
		rows, err := s.extListPage(ctx, orgID, userID, f, position, batch+1)
		if err != nil {
			return nil, nil, err
		}
		more := len(rows) > batch
		if more {
			rows = rows[:batch]
		}
		for _, r := range rows {
			scanned++
			position = &ExtCursor{At: r.at, ID: r.ID}
			if q != "" && !extMatches(r.ExtMessageSummary, q) {
				continue
			}
			out = append(out, r.ExtMessageSummary)
			if len(out) == limit {
				next = position
				return out, next, nil
			}
		}
		if !more {
			return out, nil, nil
		}
		if q == "" {
			return out, position, nil
		}
		if scanned >= MaxExtSearchScan {
			// Out of budget, not out of mail: hand back where we stopped.
			return out, position, nil
		}
	}
}

func extMatches(m ExtMessageSummary, q string) bool {
	return strings.Contains(strings.ToLower(m.Subject), q) ||
		strings.Contains(strings.ToLower(m.From.Address), q) ||
		strings.Contains(strings.ToLower(m.From.Name), q) ||
		strings.Contains(strings.ToLower(m.Snippet), q)
}

func (s *Store) extListPage(ctx context.Context, orgID, userID string, f ExtListFilter, cur *ExtCursor, n int) ([]extListRow, error) {
	args := []any{userID}
	where := []string{"m.owner_user_id = $1"}
	add := func(cond string, v any) {
		args = append(args, v)
		where = append(where, strings.Replace(cond, "?", "$"+itoa(len(args)), 1))
	}
	if f.Folder != "" {
		add("fo.role = ?", f.Folder)
	} else {
		where = append(where, "fo.role <> 'trash' AND fo.role <> 'drafts'")
	}
	if f.AccountID != "" {
		add("m.account_id = ?::uuid", f.AccountID)
	}
	if f.UnreadOnly {
		where = append(where, "NOT m.is_read")
	}
	if cur != nil {
		args = append(args, cur.At, cur.ID)
		where = append(where, "(m.received_at, m.id) < ($"+itoa(len(args)-1)+", $"+itoa(len(args))+"::uuid)")
	}
	args = append(args, n)
	sql := `SELECT m.id, m.account_id, fo.role, m.from_addr_enc, m.from_name_enc, m.subject_enc, m.snippet_enc,
			m.received_at, m.is_read, m.is_starred, m.has_attachments, a.email_enc
		FROM ext_mail_messages m
		JOIN ext_mail_folders fo ON fo.id = m.folder_id
		JOIN ext_mail_accounts a ON a.id = m.account_id
		WHERE ` + strings.Join(where, " AND ") + `
		ORDER BY m.received_at DESC, m.id DESC LIMIT $` + itoa(len(args))

	var raw []extListRow
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, sql, args...)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r extListRow
			r.Source = SourceExternal
			if err := rows.Scan(&r.ID, &r.AccountID, &r.FolderRole, &r.fromEnc, &r.nameEnc, &r.subjEnc, &r.snipEnc,
				&r.ReceivedAt, &r.IsRead, &r.IsStarred, &r.HasAttachments, &r.acctEmailEnc); err != nil {
				return err
			}
			r.at = r.ReceivedAt
			raw = append(raw, r)
		}
		if err := rows.Err(); err != nil {
			return err
		}
		rows.Close()
		var blobs [][]byte
		for _, r := range raw {
			blobs = append(blobs, r.fromEnc, r.nameEnc, r.subjEnc, r.snipEnc, r.acctEmailEnc)
		}
		return s.warmBlobs(ctx, tx, orgID, blobs...)
	})
	if err != nil {
		return nil, err
	}
	for i := range raw {
		r := &raw[i]
		if r.From.Address, err = s.decOpt(orgID, r.fromEnc); err != nil {
			return nil, err
		}
		if r.From.Name, err = s.decOpt(orgID, r.nameEnc); err != nil {
			return nil, err
		}
		if r.Subject, err = s.decOpt(orgID, r.subjEnc); err != nil {
			return nil, err
		}
		if r.Snippet, err = s.decOpt(orgID, r.snipEnc); err != nil {
			return nil, err
		}
		if r.AccountEmail, err = s.decOpt(orgID, r.acctEmailEnc); err != nil {
			return nil, err
		}
	}
	return raw, nil
}

func itoa(n int) string {
	if n < 10 {
		return string(rune('0' + n))
	}
	return itoa(n/10) + string(rune('0'+n%10))
}

// GetExtMessage opens one of the caller's messages.
func (s *Store) GetExtMessage(ctx context.Context, orgID, userID, id string) (*ExtMessageDetail, error) {
	d := &ExtMessageDetail{}
	d.Source = SourceExternal
	var fromEnc, nameEnc, subjEnc, snipEnc, toEnc, ccEnc, textEnc, htmlEnc, acctEnc []byte
	var rfc, irt *string
	type attRow struct {
		a       ExtAttachmentDTO
		nameEnc []byte
	}
	var atts []attRow
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `
			SELECT m.id, m.account_id, fo.role, m.from_addr_enc, m.from_name_enc, m.subject_enc, m.snippet_enc,
				m.to_enc, m.cc_enc, m.body_text_enc, m.body_html_enc, m.body_state, m.rfc_message_id, m.in_reply_to,
				m.received_at, m.is_read, m.is_starred, m.is_answered, m.has_attachments, a.email_enc
			FROM ext_mail_messages m
			JOIN ext_mail_folders fo ON fo.id = m.folder_id
			JOIN ext_mail_accounts a ON a.id = m.account_id
			WHERE m.id = $1 AND m.owner_user_id = $2`, id, userID).
			Scan(&d.ID, &d.AccountID, &d.FolderRole, &fromEnc, &nameEnc, &subjEnc, &snipEnc, &toEnc, &ccEnc,
				&textEnc, &htmlEnc, &d.BodyState, &rfc, &irt, &d.ReceivedAt, &d.IsRead, &d.IsStarred, &d.IsAnswered,
				&d.HasAttachments, &acctEnc)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		rows, err := tx.Query(ctx, `SELECT id, filename_enc, content_type, COALESCE(content_id,''), size_bytes, is_inline, verdict
			FROM ext_mail_attachments WHERE message_id = $1 ORDER BY part_path`, id)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r attRow
			if err := rows.Scan(&r.a.ID, &r.nameEnc, &r.a.ContentType, &r.a.ContentID, &r.a.Size, &r.a.Inline, &r.a.Verdict); err != nil {
				return err
			}
			atts = append(atts, r)
		}
		if err := rows.Err(); err != nil {
			return err
		}
		rows.Close()
		blobs := [][]byte{fromEnc, nameEnc, subjEnc, snipEnc, toEnc, ccEnc, textEnc, htmlEnc, acctEnc}
		for _, r := range atts {
			blobs = append(blobs, r.nameEnc)
		}
		return s.warmBlobs(ctx, tx, orgID, blobs...)
	})
	if err != nil {
		return nil, err
	}
	dec := func(b []byte) string {
		v, e := s.decOpt(orgID, b)
		if e != nil && err == nil {
			err = e
		}
		return v
	}
	d.From = ExtAddr{Address: dec(fromEnc), Name: dec(nameEnc)}
	d.Subject, d.Snippet, d.AccountEmail = dec(subjEnc), dec(snipEnc), dec(acctEnc)
	d.BodyText, d.BodyHTML = dec(textEnc), dec(htmlEnc)
	_ = json.Unmarshal([]byte(dec(toEnc)), &d.To)
	_ = json.Unmarshal([]byte(dec(ccEnc)), &d.Cc)
	if rfc != nil {
		d.RFCID = *rfc
	}
	if irt != nil {
		d.InReplyTo = *irt
	}
	d.Attachments = []ExtAttachmentDTO{}
	for _, r := range atts {
		r.a.Filename = dec(r.nameEnc)
		d.Attachments = append(d.Attachments, r.a)
	}
	if err != nil {
		return nil, err
	}
	return d, nil
}

// ExtMessageRef is what a provider-side action needs to address one message.
type ExtMessageRef struct {
	ID          string
	AccountID   string
	FolderID    string
	FolderName  string
	FolderRole  string
	UID         uint32
	UIDValidity int64
}

// GetExtMessageRef resolves a message the caller owns to its provider address.
func (s *Store) GetExtMessageRef(ctx context.Context, orgID, userID, id string) (*ExtMessageRef, error) {
	r := &ExtMessageRef{}
	var nameEnc []byte
	var uid int64
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `SELECT m.id, m.account_id, m.folder_id, fo.remote_name_enc, fo.role, m.uid, m.uidvalidity
			FROM ext_mail_messages m JOIN ext_mail_folders fo ON fo.id = m.folder_id
			WHERE m.id = $1 AND m.owner_user_id = $2`, id, userID).
			Scan(&r.ID, &r.AccountID, &r.FolderID, &nameEnc, &r.FolderRole, &uid, &r.UIDValidity)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		r.FolderName, err = s.crypto.Decrypt(ctx, tx, orgID, nameEnc)
		return err
	})
	if err != nil {
		return nil, err
	}
	r.UID = uint32(uid)
	return r, nil
}

// GetExtAttachmentRef resolves an attachment of a message the caller owns.
type ExtAttachmentRef struct {
	ExtAttachmentDTO
	Message  ExtMessageRef
	PartPath string
	Encoding string
}

func (s *Store) GetExtAttachmentRef(ctx context.Context, orgID, userID, messageID, attID string) (*ExtAttachmentRef, error) {
	msg, err := s.GetExtMessageRef(ctx, orgID, userID, messageID)
	if err != nil {
		return nil, err
	}
	r := &ExtAttachmentRef{Message: *msg}
	var nameEnc []byte
	err = s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `SELECT id, filename_enc, content_type, COALESCE(content_id,''), size_bytes, is_inline, verdict, part_path, encoding
			FROM ext_mail_attachments WHERE id = $1 AND message_id = $2`, attID, messageID).
			Scan(&r.ID, &nameEnc, &r.ContentType, &r.ContentID, &r.Size, &r.Inline, &r.Verdict, &r.PartPath, &r.Encoding)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		r.Filename, err = s.crypto.Decrypt(ctx, tx, orgID, nameEnc)
		return err
	})
	if err != nil {
		return nil, err
	}
	return r, nil
}

// RecordExtAttachmentVerdict stores the outcome of a download-time inspection.
func (s *Store) RecordExtAttachmentVerdict(ctx context.Context, orgID, attID, verdict, scanner string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_attachments SET verdict = $2, scanner = NULLIF($3,''), scanned_at = now() WHERE id = $1`,
			attID, verdict, scanner)
		return err
	})
}

// SetExtLocalFlags applies a flag change locally AFTER the provider accepted it.
func (s *Store) SetExtLocalFlags(ctx context.Context, orgID, userID, id string, read, starred *bool) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE ext_mail_messages SET is_read = COALESCE($3, is_read), is_starred = COALESCE($4, is_starred), updated_at = now()
			WHERE id = $1 AND owner_user_id = $2`, id, userID, read, starred)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrNotFound
		}
		return nil
	})
}

// RemoveExtLocalMessage drops one local row (after the provider moved/deleted it).
func (s *Store) RemoveExtLocalMessage(ctx context.Context, orgID, userID, id string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `DELETE FROM ext_mail_attachments WHERE message_id = $1
			AND EXISTS (SELECT 1 FROM ext_mail_messages WHERE id = $1 AND owner_user_id = $2)`, id, userID); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `DELETE FROM ext_mail_messages WHERE id = $1 AND owner_user_id = $2`, id, userID)
		return err
	})
}

// ExtFolderByRole returns a mirrored folder's remote name for an account (for
// archive/trash targets).
func (s *Store) ExtFolderByRole(ctx context.Context, orgID, accountID, role string) (string, error) {
	var name string
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var enc []byte
		if err := tx.QueryRow(ctx, `SELECT remote_name_enc FROM ext_mail_folders WHERE account_id = $1 AND role = $2 ORDER BY created_at LIMIT 1`,
			accountID, role).Scan(&enc); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		var e error
		name, e = s.crypto.Decrypt(ctx, tx, orgID, enc)
		return e
	})
	return name, err
}

// ExtAccountCreds loads one of the caller's accounts WITH credentials, for a
// provider-side action performed on their behalf (never serialised).
func (s *Store) ExtAccountCreds(ctx context.Context, orgID, userID, accountID string) (*ExtAccountWork, error) {
	w := &ExtAccountWork{OrgID: orgID, OwnerUserID: userID}
	var userEnc, secretEnc, emailEnc, nameEnc []byte
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `SELECT id, provider, auth_kind, email_enc, display_name_enc, username_enc, secret_enc,
			imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security, status, retention_days
			FROM ext_mail_accounts WHERE id = $1 AND owner_user_id = $2`, accountID, userID).
			Scan(&w.ID, &w.Provider, &w.AuthKind, &emailEnc, &nameEnc, &userEnc, &secretEnc,
				&w.IMAPHost, &w.IMAPPort, &w.IMAPSecurity, &w.SMTPHost, &w.SMTPPort, &w.SMTPSecurity, &w.Status, &w.RetentionDays)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		if w.Username, err = s.crypto.Decrypt(ctx, tx, orgID, userEnc); err != nil {
			return err
		}
		if w.Email, err = s.decryptTx(ctx, tx, orgID, emailEnc); err != nil {
			return err
		}
		if w.DisplayName, err = s.decryptTx(ctx, tx, orgID, nameEnc); err != nil {
			return err
		}
		w.Secret, err = s.crypto.Decrypt(ctx, tx, orgID, secretEnc)
		return err
	})
	if err != nil {
		return nil, err
	}
	return w, nil
}

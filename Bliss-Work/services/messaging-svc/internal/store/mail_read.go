package store

import (
	"context"
	"errors"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/readcache"
)

// GetMail returns one complete mail for a caller who is entitled to read it.
//
// Entitlement is the mail_deliveries row and nothing else: being in the org, or
// knowing the id, is not enough. That single check covers author, To, Cc and
// Bcc alike, and is the same rule the attachment download re-runs on every hit.
//
// Cache-aside, keyed per (org, mail, reader) — see readcache.MailKey for why
// this is safe where the feed reads are not. Only a SENT or RECEIVED result is
// cached: a DRAFT is the composer's own mutable in-progress content (autosaved
// by SaveMailDraft) and caching it would serve stale text moments after the
// next keystroke, so it is deliberately excluded rather than TTL'd away.
func (s *Store) GetMail(ctx context.Context, orgID, userID, mailID string) (*MailDTO, error) {
	key := readcache.MailKey(orgID, mailID, userID)
	if hit, ok := readcache.GetJSON[MailDTO](ctx, s.cache, key); ok {
		return &hit, nil
	}
	d, err := s.getMailUncached(ctx, orgID, userID, mailID)
	if err != nil {
		return nil, err
	}
	if d.Status != MailStatusDraft {
		readcache.SetJSON(ctx, s.cache, key, d, readcache.MailTTL)
	}
	return d, nil
}

func (s *Store) getMailUncached(ctx context.Context, orgID, userID, mailID string) (*MailDTO, error) {
	var d MailDTO
	d.MailID = mailID
	var fromEnc, nameEnc, subjEnc, bodyEnc, htmlEnc []byte
	var rawRecips []rawMailRecipient
	var rawAtts []rawMailAttachment
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var (
			sentAt *time.Time
			readAt *time.Time
			author *string
		)
		qerr := tx.QueryRow(ctx, `
			SELECT d.folder, d.read_at, m.status, m.author_user_id::text, m.sent_at,
			       m.from_address_enc, m.from_name_enc, m.subject_enc,
			       m.body_text_enc, m.body_html_enc
			FROM mail_deliveries d
			JOIN mail_messages m ON m.id = d.mail_id AND m.org_id = d.org_id
			WHERE d.mail_id = $1 AND d.owner_user_id = $2 AND d.org_id = $3`,
			mailID, userID, orgID).Scan(
			&d.Folder, &readAt, &d.Status, &author, &sentAt,
			&fromEnc, &nameEnc, &subjEnc, &bodyEnc, &htmlEnc)
		if errors.Is(qerr, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if qerr != nil {
			return qerr
		}
		d.FromUserID = author
		if sentAt != nil {
			d.SentAt = sentAt.UTC().Format("2006-01-02T15:04:05.000Z")
		}
		if readAt != nil {
			r := readAt.UTC().Format("2006-01-02T15:04:05.000Z")
			d.ReadAt = &r
		}

		isAuthor := author != nil && *author == userID
		var rerr error
		rawRecips, rerr = s.loadRawMailRecipients(ctx, tx, orgID, mailID, userID, isAuthor)
		if rerr != nil {
			return rerr
		}

		var aerr error
		rawAtts, aerr = s.loadRawMailAttachments(ctx, tx, orgID, mailID)
		if aerr != nil {
			return aerr
		}

		// Warm every DEK version this mail needs while the tx (and its pooled
		// connection) is still open; every Decrypt below runs after commit with
		// no connection held — see ListChannels' comment on Phase 11 and
		// internal/crypto/crypto.go's "Batch decrypt" section. A single mail can
		// carry five header ciphertexts plus one per recipient/attachment, so
		// this is the same connection-hold hazard as a list endpoint, just
		// spread across fields instead of rows.
		versions := map[int]struct{}{}
		peek := func(blob []byte) {
			if v, ok := s.crypto.PeekVersion(blob); ok {
				versions[v] = struct{}{}
			}
		}
		peek(fromEnc)
		peek(nameEnc)
		peek(subjEnc)
		peek(bodyEnc)
		peek(htmlEnc)
		for _, r := range rawRecips {
			peek(r.encAddr)
		}
		for _, r := range rawAtts {
			peek(r.nameEnc)
		}
		return s.crypto.WarmVersions(ctx, tx, orgID, versions)
	})
	if err != nil {
		return nil, err
	}

	// Decrypt with no open connection at all — see the comment above.
	dec := func(blob []byte) (string, error) {
		if blob == nil {
			return "", nil
		}
		return s.crypto.DecryptCached(orgID, blob)
	}
	var derr error
	if d.FromAddress, derr = dec(fromEnc); derr != nil {
		return nil, derr
	}
	if d.FromName, derr = dec(nameEnc); derr != nil {
		return nil, derr
	}
	if d.Subject, derr = dec(subjEnc); derr != nil {
		return nil, derr
	}
	if d.BodyText, derr = dec(bodyEnc); derr != nil {
		return nil, derr
	}
	if htmlEnc != nil {
		html, herr := dec(htmlEnc)
		if herr != nil {
			return nil, herr
		}
		d.BodyHTML = &html
	}

	recips := make([]MailRecipientDTO, 0, len(rawRecips))
	for _, r := range rawRecips {
		addr, aerr := s.crypto.DecryptCached(orgID, r.encAddr)
		if aerr != nil {
			return nil, aerr
		}
		recips = append(recips, MailRecipientDTO{
			Kind: r.kind, Address: addr, UserID: r.userID, DisplayName: r.name,
		})
	}
	d.Recipients = recips

	atts := make([]MailAttachmentDTO, 0, len(rawAtts))
	for _, r := range rawAtts {
		a := r.a
		if r.nameEnc != nil {
			name, nerr := s.crypto.DecryptCached(orgID, r.nameEnc)
			if nerr != nil {
				return nil, nerr
			}
			a.Filename = name
		} else if r.namePln != nil {
			a.Filename = *r.namePln
		}
		atts = append(atts, a)
	}
	d.Attachments = atts

	return &d, nil
}

// rawMailRecipient is one mail_recipients row before its address is
// decrypted, so the result set can be fully materialized — and the DEK
// versions it needs warmed — before releasing the tx. See getMailUncached.
type rawMailRecipient struct {
	kind    string
	encAddr []byte
	userID  *string
	name    *string
}

// loadRawMailRecipients returns the header this particular reader is entitled
// to see, undecrypted.
//
// Bcc is the whole reason this takes a viewer: the author sees the list they
// typed, everyone else sees To and Cc — plus their OWN Bcc entry, because a
// person who was blind-copied is entitled to know that is how the mail reached
// them, and hiding it would make the mail look misaddressed.
func (s *Store) loadRawMailRecipients(
	ctx context.Context, tx pgx.Tx, orgID, mailID, viewerID string, isAuthor bool,
) ([]rawMailRecipient, error) {
	rows, err := tx.Query(ctx, `
		SELECT r.kind, r.address_enc, r.user_id::text,
		       COALESCE(up.display_name, up.username)
		FROM mail_recipients r
		LEFT JOIN user_projection up ON up.user_id = r.user_id
		WHERE r.mail_id = $1 AND r.org_id = $2
		  AND ($3 OR r.kind <> 'BCC' OR r.user_id::text = $4)
		ORDER BY CASE r.kind WHEN 'TO' THEN 0 WHEN 'CC' THEN 1 ELSE 2 END, r.position`,
		mailID, orgID, isAuthor, viewerID)
	if err != nil {
		return nil, err
	}
	var raws []rawMailRecipient
	for rows.Next() {
		var r rawMailRecipient
		if err := rows.Scan(&r.kind, &r.encAddr, &r.userID, &r.name); err != nil {
			rows.Close()
			return nil, err
		}
		raws = append(raws, r)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, err
	}
	return raws, nil
}

// rawMailAttachment is one attachments row before its filename is decrypted.
// See loadRawMailAttachments.
type rawMailAttachment struct {
	a       MailAttachmentDTO
	nameEnc []byte
	namePln *string
}

// loadRawMailAttachments lists the files on a mail, undecrypted. Thumbnails
// are excluded: they are a rendering detail of their parent, not separate
// attachments.
func (s *Store) loadRawMailAttachments(
	ctx context.Context, tx pgx.Tx, orgID, mailID string,
) ([]rawMailAttachment, error) {
	rows, err := tx.Query(ctx, `
		SELECT id::text, filename, filename_enc, mime, size_bytes
		FROM attachments
		WHERE org_id = $1 AND scope = 'mail' AND scope_id = $2 AND role = 'file'
		ORDER BY created_at`,
		orgID, mailID)
	if err != nil {
		return nil, err
	}
	var raws []rawMailAttachment
	for rows.Next() {
		var r rawMailAttachment
		if err := rows.Scan(&r.a.ID, &r.namePln, &r.nameEnc, &r.a.Mime, &r.a.SizeBytes); err != nil {
			rows.Close()
			return nil, err
		}
		raws = append(raws, r)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, err
	}
	return raws, nil
}

// loadMailAttachments lists the files on a mail with filenames decrypted
// in-tx. Used only by the single-attachment-set call site in mail_deliver.go;
// getMailUncached uses loadRawMailAttachments directly so it can warm DEK
// versions once across the whole mail (header fields, recipients and
// attachments together) and decrypt everything after the tx commits.
func (s *Store) loadMailAttachments(
	ctx context.Context, tx pgx.Tx, orgID, mailID string,
) ([]MailAttachmentDTO, error) {
	raws, err := s.loadRawMailAttachments(ctx, tx, orgID, mailID)
	if err != nil {
		return nil, err
	}
	out := make([]MailAttachmentDTO, 0, len(raws))
	for _, r := range raws {
		a := r.a
		if r.nameEnc != nil {
			name, derr := s.crypto.Decrypt(ctx, tx, orgID, r.nameEnc)
			if derr != nil {
				return nil, derr
			}
			a.Filename = name
		} else if r.namePln != nil {
			a.Filename = *r.namePln
		}
		out = append(out, a)
	}
	return out, nil
}

// MarkMailRead stamps read_at and clears the feed row's unread badge.
//
// Idempotent: read_at is only set the first time (COALESCE), so re-opening a
// mail does not keep moving the timestamp forward, and the unread reset is a
// no-op on a row that is already at zero.
//
// Invalidates this caller's cached GetMail response AFTER the commit — read_at
// is the one field a cached mail can go stale on (see GetMail) — never before:
// invalidating first would leave a window where a concurrent GetMail
// repopulates the cache from the pre-commit (unread) state right before this
// commits, and nothing would invalidate it again (see readcache.Del's doc).
func (s *Store) MarkMailRead(ctx context.Context, orgID, userID, mailID string) error {
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		ct, err := tx.Exec(ctx, `
			UPDATE mail_deliveries
			SET read_at = COALESCE(read_at, now())
			WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3`,
			mailID, userID, orgID)
		if err != nil {
			return err
		}
		if ct.RowsAffected() == 0 {
			return ErrNotFound
		}
		if _, err = tx.Exec(ctx, `
			UPDATE inbox_items
			SET unread_count = 0, updated_at = now()
			WHERE owner_user_id = $1 AND item_kind = 'MAIL' AND ref_id = $2`,
			userID, mailID); err != nil {
			return err
		}
		// Write-back to this owner's own connected mailbox, if they have one —
		// see MailOwnerStateChanged's doc. ct.RowsAffected() above already
		// confirmed mail_deliveries had a row to mark, so this is never emitted
		// for a mail this owner cannot actually read.
		isRead := true
		return insertOutbox(ctx, tx, mailID, events.MailOwnerStateChanged{
			Type:        events.TypeMailOwnerStateChanged,
			EventID:     uuid.Must(uuid.NewV7()).String(),
			OrgID:       orgID,
			OccurredAt:  nowISO(),
			MailID:      mailID,
			OwnerUserID: userID,
			IsRead:      &isRead,
		})
	})
	if err != nil {
		return err
	}
	readcache.Del(ctx, s.cache, readcache.MailKey(orgID, mailID, userID))
	return nil
}

// SetMailReadForOwner mirrors ONE owner's Outlook read/unread state into their
// own BlissWork mail_deliveries row — the INBOUND half of read-state sync
// (integrations-svc's mail_sync_worker, reporting what it saw on the delta
// walk of the connected user's own mailbox).
//
// Deliberately NOT MarkMailRead: that function emits MailOwnerStateChanged on
// every call, which exists to carry a BlissWork-side read action OUT to
// Outlook. Reusing it here would echo the very change this call is reacting
// to right back at integrations-svc — see HideMailForOwner's identical
// reasoning for the delete direction.
//
// Unlike MarkMailRead, this can also go backwards (isRead=false): Outlook's
// own unread state is the thing being mirrored, not a one-way "has been
// opened" flag.
//
// RLS: bypass — trusted service-to-service path, org/owner from the caller.
func (s *Store) SetMailReadForOwner(ctx context.Context, orgID, ownerUserID, mailID string, isRead bool) error {
	return s.withBypass(ctx, func(tx pgx.Tx) error {
		ct, err := tx.Exec(ctx, `
			UPDATE mail_deliveries
			SET read_at = CASE WHEN $4 THEN COALESCE(read_at, now()) ELSE NULL END
			WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3`,
			mailID, ownerUserID, orgID, isRead)
		if err != nil {
			return err
		}
		if ct.RowsAffected() == 0 {
			return ErrNotFound
		}
		unread := 0
		if !isRead {
			unread = 1
		}
		_, err = tx.Exec(ctx, `
			UPDATE inbox_items
			SET unread_count = $3, updated_at = now()
			WHERE owner_user_id = $1 AND item_kind = 'MAIL' AND ref_id = $2`,
			ownerUserID, mailID, unread)
		return err
	})
}

// requireMailReader is the attachments.scope='mail' membership rule. Same
// predicate as GetMail, which is the point: one definition of "may read this
// mail" serves the mail itself and every file on it.
func requireMailReader(ctx context.Context, tx pgx.Tx, orgID, mailID, userID string) error {
	var ok bool
	err := tx.QueryRow(ctx, `
		SELECT EXISTS (
		    SELECT 1 FROM mail_deliveries
		    WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3
		)`, mailID, userID, orgID).Scan(&ok)
	if err != nil {
		return err
	}
	if !ok {
		return ErrForbidden
	}
	return nil
}

// SentMailAttachment is one file on a sent mail, resolved far enough to stream
// it: the content address plus what the MIME part needs.
type SentMailAttachment struct {
	SHA256    string
	Filename  string
	Mime      string
	SizeBytes int64
}

// GetSentMailAttachment resolves one attachment for the SMTP relay.
//
// There is no user here, so the usual scope-membership check has nothing to run
// against. What authorizes the read instead is the pair the caller must already
// know AND the state of the mail:
//
//   - the attachment must be scoped to THIS mail (scope='mail', scope_id) and be
//     a file rather than a thumbnail, so holding the internal token plus one
//     attachment id does not reach files on other mails;
//   - the mail must be SENT. A draft's attachments are still expiring-by-default
//     and belong to nobody but their author, and no outbound event exists for one
//     — so a request naming a draft is either a bug or a probe, and is refused.
//
// Deliberately NOT reusing GetAttachmentForDownload: that one re-verifies a
// human's membership on every hit, which is the right rule for a browser and the
// wrong shape for a service that is not acting as anybody.
func (s *Store) GetSentMailAttachment(ctx context.Context, orgID, mailID, attachmentID string) (*SentMailAttachment, error) {
	if _, err := uuid.Parse(mailID); err != nil {
		return nil, ErrNotFound
	}
	if _, err := uuid.Parse(attachmentID); err != nil {
		return nil, ErrNotFound
	}
	out := &SentMailAttachment{}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var namePlain *string
		var nameEnc []byte
		err := tx.QueryRow(ctx, `
			SELECT a.sha256, a.mime, a.size_bytes, a.filename, a.filename_enc
			FROM attachments a
			JOIN mail_messages m
			  ON m.id = a.scope_id AND m.org_id = a.org_id AND m.status = 'SENT'
			WHERE a.id = $1 AND a.org_id = $2 AND a.scope = 'mail'
			  AND a.scope_id = $3 AND a.role = 'file'`,
			attachmentID, orgID, mailID).Scan(
			&out.SHA256, &out.Mime, &out.SizeBytes, &namePlain, &nameEnc)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		// filename_enc is the source of truth; the plaintext column is the
		// fallback for un-backfilled rows, exactly as loadMailAttachments has it.
		if nameEnc != nil {
			dec, derr := s.crypto.Decrypt(ctx, tx, orgID, nameEnc)
			if derr != nil {
				return derr
			}
			out.Filename = dec
		} else if namePlain != nil {
			out.Filename = *namePlain
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

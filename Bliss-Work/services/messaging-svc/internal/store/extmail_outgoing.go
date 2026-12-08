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
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// The outgoing queue for mail sent through a member's own SMTP server.

// ExtOutgoingStatus is what the API reports about a queued send.
type ExtOutgoingStatus struct {
	ID        string `json:"id"`
	AccountID string `json:"accountId"`
	// queued | sending | sent | failed | ambiguous | held | discarded
	Status   string `json:"status"`
	Attempts int    `json:"attempts"`
	Error    string `json:"error,omitempty"` // machine code
	// ProviderCode is the SMTP reply code of the last attempt that got one (250 on success).
	ProviderCode int `json:"providerCode,omitempty"`
	// Resolution says how an ambiguous send was settled: found_in_sent, not_found_in_sent_retry,
	// user_resend, user_discard, expired.
	Resolution string     `json:"resolution,omitempty"`
	SentAt     *time.Time `json:"sentAt,omitempty"`
	CreatedAt  time.Time  `json:"createdAt"`
}

// EnqueueExtOutgoingInput is one composed message to send.
type EnqueueExtOutgoingInput struct {
	OrgID, UserID, AccountID string
	MailFrom                 string
	Rcpts                    []string
	Raw                      []byte
	IdempotencyKey           string
	// MessageID is the RFC 5322 Message-ID inside Raw. Recorded so an ambiguous send can
	// be looked up in the provider's Sent folder, and kept identical across retries so a
	// receiver can de-duplicate even if a copy does get through twice.
	MessageID string
	// StagedIDs are the staged attachments embedded in Raw. They are consumed (marked
	// used, bytes erased) in the SAME transaction that queues the message, so one staged
	// file can never ride on two sends, and a failed queue leaves them untouched.
	StagedIDs []string
}

// EnqueueExtOutgoing queues a message. A repeated idempotency key for the same
// account returns the original row (created=false) instead of queueing — and so
// sending — a second copy.
func (s *Store) EnqueueExtOutgoing(ctx context.Context, in EnqueueExtOutgoingInput) (id string, created bool, err error) {
	id = uuid.Must(uuid.NewV7()).String()
	err = s.withOrg(ctx, in.OrgID, func(tx pgx.Tx) error {
		var owner string
		if e := tx.QueryRow(ctx, `SELECT owner_user_id FROM ext_mail_accounts WHERE id = $1 FOR SHARE`, in.AccountID).Scan(&owner); e != nil {
			if errors.Is(e, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return e
		}
		if owner != in.UserID {
			return ErrNotFound
		}
		from, e := s.crypto.Encrypt(ctx, tx, in.OrgID, in.MailFrom)
		if e != nil {
			return e
		}
		rj, _ := json.Marshal(in.Rcpts)
		rc, e := s.crypto.Encrypt(ctx, tx, in.OrgID, string(rj))
		if e != nil {
			return e
		}
		raw, e := s.crypto.Encrypt(ctx, tx, in.OrgID, string(in.Raw))
		if e != nil {
			return e
		}
		var key *string
		if in.IdempotencyKey != "" {
			key = &in.IdempotencyKey
		}
		var got string
		e = tx.QueryRow(ctx, `
			INSERT INTO ext_mail_outgoing (id, org_id, account_id, owner_user_id, mail_from_enc, rcpts_enc, raw_enc, idempotency_key, message_id, size_bytes)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
			ON CONFLICT (account_id, idempotency_key) DO NOTHING RETURNING id`,
			id, in.OrgID, in.AccountID, in.UserID, from, rc, raw, key, nullIfEmpty(pgText(in.MessageID)), int64(len(in.Raw))).Scan(&got)
		if errors.Is(e, pgx.ErrNoRows) {
			created = false
			return tx.QueryRow(ctx, `SELECT id FROM ext_mail_outgoing WHERE account_id = $1 AND idempotency_key = $2`,
				in.AccountID, in.IdempotencyKey).Scan(&id)
		}
		created = true
		if e != nil {
			return e
		}
		if len(in.StagedIDs) > 0 {
			tag, e := tx.Exec(ctx, `UPDATE ext_mail_staged_attachments SET state = 'used', used_outgoing_id = $1, bytes_enc = NULL
				WHERE id = ANY($2::uuid[]) AND owner_user_id = $3 AND account_id = $4 AND state = 'staged' AND expires_at > now()`,
				id, in.StagedIDs, in.UserID, in.AccountID)
			if e != nil {
				return e
			}
			if int(tag.RowsAffected()) != len(in.StagedIDs) {
				return ErrStagedGone // another send took one first: roll the whole queue back
			}
		}
		return nil
	})
	return id, created, err
}

// ExtOutgoingWork is a leased queue row, decrypted.
type ExtOutgoingWork struct {
	ID, OrgID, AccountID, OwnerUserID string
	MailFrom                          string
	Rcpts                             []string
	Raw                               []byte
	MessageID                         string
	Attempts                          int
	CreatedAt                         time.Time
	AttemptID                         string // the attempt row opened for THIS claim
}

// ExtOutgoingHoldLimit is how long a send may stay held for lack of entitlement
// before it is failed. Long enough to ride out a lapsed payment being fixed, short
// enough that a message does not go out days after the member wrote it.
const ExtOutgoingHoldLimit = 24 * time.Hour

// ClaimExtOutgoing leases up to n due sends (SKIP LOCKED).
//
// Claimable: queued, held, and a 'sending' row whose lease expired AND whose DATA
// phase never began (the server never received the message, so retrying cannot
// duplicate it). A 'sending' row that DID begin DATA is never re-claimed here —
// SettleStaleExtSending turns it into 'ambiguous' instead.
func (s *Store) ClaimExtOutgoing(ctx context.Context, n int, lease time.Duration) ([]ExtOutgoingWork, error) {
	type raw struct {
		w                   ExtOutgoingWork
		from, rcpts, rawEnc []byte
		mid                 *string
	}
	var claimed []raw
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			UPDATE ext_mail_outgoing o SET status = 'sending', attempts = attempts + 1, lease_until = now() + $1::interval
			WHERE o.id IN (SELECT id FROM ext_mail_outgoing
				WHERE next_attempt_at <= now()
				  AND ( status IN ('queued','held')
				        OR (status = 'sending' AND lease_until < now() AND data_started_at IS NULL) )
				  AND (lease_until IS NULL OR lease_until < now())
				ORDER BY next_attempt_at LIMIT $2 FOR UPDATE SKIP LOCKED)
			RETURNING o.id, o.org_id, o.account_id, o.owner_user_id, o.mail_from_enc, o.rcpts_enc, o.raw_enc, o.attempts, o.message_id, o.created_at`,
			lease.String(), n)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r raw
			if err := rows.Scan(&r.w.ID, &r.w.OrgID, &r.w.AccountID, &r.w.OwnerUserID, &r.from, &r.rcpts, &r.rawEnc, &r.w.Attempts, &r.mid, &r.w.CreatedAt); err != nil {
				return err
			}
			if r.mid != nil {
				r.w.MessageID = *r.mid
			}
			claimed = append(claimed, r)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	var out []ExtOutgoingWork
	for _, r := range claimed {
		w := r.w
		derr := s.withOrg(ctx, w.OrgID, func(tx pgx.Tx) error {
			var e error
			if w.MailFrom, e = s.crypto.Decrypt(ctx, tx, w.OrgID, r.from); e != nil {
				return e
			}
			rj, e := s.crypto.Decrypt(ctx, tx, w.OrgID, r.rcpts)
			if e != nil {
				return e
			}
			if e = json.Unmarshal([]byte(rj), &w.Rcpts); e != nil {
				return e
			}
			rw, e := s.crypto.Decrypt(ctx, tx, w.OrgID, r.rawEnc)
			w.Raw = []byte(rw)
			if e != nil {
				return e
			}
			w.AttemptID = uuid.Must(uuid.NewV7()).String()
			_, e = tx.Exec(ctx, `INSERT INTO ext_mail_send_attempts (id, org_id, outgoing_id, attempt) VALUES ($1,$2,$3,$4)`,
				w.AttemptID, w.OrgID, w.ID, w.Attempts)
			return e
		})
		if derr != nil {
			ferr := s.FinishExtOutgoing(ctx, w.OrgID, w.ID, ExtOutgoingResult{Status: "failed", ErrCode: "decrypt_failed"})
			logClaimDecryptFailure("ext_mail_outgoing", w.ID, w.OrgID, derr, ferr)
			continue
		}
		out = append(out, w)
	}
	return out, nil
}

// MarkExtDataStarted durably records that the DATA phase is about to begin. After
// this point a crash is recoverable only as "ambiguous". It also fences: it fails
// unless THIS claim (identified by its attempt number, which every claim increments)
// still holds an unexpired lease, so a worker that overran its lease cannot start
// sending a message another worker has since re-claimed.
func (s *Store) MarkExtDataStarted(ctx context.Context, orgID, id string, attempt int) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET data_started_at = now()
			WHERE id = $1 AND status = 'sending' AND lease_until > now() AND attempts = $2`, id, attempt)
		if err != nil {
			return err
		}
		if tag.RowsAffected() == 0 {
			return ErrExtLeaseLost
		}
		return nil
	})
}

// SettleStaleExtSending turns sends whose worker vanished AFTER the DATA phase began
// into 'ambiguous' — never back into the queue. Returns how many.
func (s *Store) SettleStaleExtSending(ctx context.Context) (int, error) {
	n := 0
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			UPDATE ext_mail_outgoing SET status = 'ambiguous', lease_until = NULL, resolution = NULL, last_error = 'lease_expired_after_data'
			WHERE status = 'sending' AND lease_until < now() AND data_started_at IS NOT NULL
			RETURNING id, org_id, attempts`)
		if err != nil {
			return err
		}
		type k struct {
			id, org string
			att     int
		}
		var ks []k
		for rows.Next() {
			var x k
			if err := rows.Scan(&x.id, &x.org, &x.att); err != nil {
				rows.Close()
				return err
			}
			ks = append(ks, x)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}
		for _, x := range ks {
			if _, err := tx.Exec(ctx, `UPDATE ext_mail_send_attempts SET outcome = 'ambiguous', finished_at = now(), data_sent = true
				WHERE outgoing_id = $1 AND attempt = $2 AND finished_at IS NULL`, x.id, x.att); err != nil {
				return err
			}
		}
		n = len(ks)
		return nil
	})
	return n, err
}

// ExtOutgoingResult is how an attempt (or a resolution) ended.
type ExtOutgoingResult struct {
	// Status: sent | failed | queued (retry after Retry) | ambiguous | discarded.
	Status     string
	ErrCode    string
	Retry      time.Duration
	Resolution string
	// Provider's final SMTP reply, when there was one.
	ProviderCode  int
	ProviderReply string
}

// FinishExtOutgoing records the outcome of a send. A sent / failed / discarded row
// has its message body and recipients wiped: the queue is not an archive of what
// members wrote. An AMBIGUOUS row keeps them — the member may decide to resend.
// A row that is already sent / failed / discarded is final and is left alone (the
// UPDATE matches nothing): a late or duplicate settle must never flip a delivered
// message back into the queue or overwrite the member's decision.
func (s *Store) FinishExtOutgoing(ctx context.Context, orgID, id string, r ExtOutgoingResult) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var code, res *string
		if r.ErrCode != "" {
			code = &r.ErrCode
		}
		if r.Resolution != "" {
			res = &r.Resolution
		}
		var replyEnc []byte
		if r.ProviderReply != "" {
			var err error
			if replyEnc, err = s.crypto.Encrypt(ctx, tx, orgID, r.ProviderReply); err != nil {
				return err
			}
		}
		wipe := r.Status == "sent" || r.Status == "failed" || r.Status == "discarded"
		_, err := tx.Exec(ctx, `
			UPDATE ext_mail_outgoing SET status = $2, last_error = $3, lease_until = NULL,
				next_attempt_at = now() + $4::interval,
				sent_at = CASE WHEN $2 = 'sent' THEN now() ELSE sent_at END,
				resolution = coalesce($6, resolution),
				provider_code = coalesce(NULLIF($7,0), provider_code),
				provider_reply_enc = coalesce($8, provider_reply_enc),
				raw_enc = CASE WHEN $5 THEN ''::bytea ELSE raw_enc END,
				rcpts_enc = CASE WHEN $5 THEN ''::bytea ELSE rcpts_enc END
			WHERE id = $1 AND status IN ('queued', 'held', 'sending', 'ambiguous')`, id, r.Status, code, r.Retry.String(), wipe, res, r.ProviderCode, replyEnc)
		return err
	})
}

// HoldExtOutgoing parks a send that cannot go out because the member/org is not
// entitled right now. It does not consume an attempt, and a held send whose hold
// exceeds ExtOutgoingHoldLimit is failed by the caller.
func (s *Store) HoldExtOutgoing(ctx context.Context, orgID, id string, retry time.Duration) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET status = 'held', attempts = greatest(attempts - 1, 0),
			lease_until = NULL, next_attempt_at = now() + $2::interval, last_error = NULL WHERE id = $1 AND status = 'sending'`, id, retry.String())
		return err
	})
}

// SettleExtSendPanic is what a worker does for a send it was in the middle of when it
// panicked. If the DATA phase had begun the message may have been delivered, so it
// becomes 'ambiguous' (never retried by itself); otherwise the server never had it
// and it goes back in the queue. A row that is no longer 'sending' (it had already
// been settled before the panic) is left untouched. Returns the resulting status, or
// "" when nothing changed.
func (s *Store) SettleExtSendPanic(ctx context.Context, orgID, id string, retry time.Duration) (string, error) {
	var out string
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `UPDATE ext_mail_outgoing SET
				status = CASE WHEN data_started_at IS NOT NULL THEN 'ambiguous' ELSE 'queued' END,
				last_error = 'internal_error', lease_until = NULL,
				next_attempt_at = CASE WHEN data_started_at IS NOT NULL THEN next_attempt_at ELSE now() + $2::interval END
			WHERE id = $1 AND status = 'sending' RETURNING status`, id, retry.String()).Scan(&out)
		if errors.Is(err, pgx.ErrNoRows) {
			out = ""
			return nil
		}
		return err
	})
	return out, err
}

// FinishExtSendAttempt closes the attempt row opened at claim time.
func (s *Store) FinishExtSendAttempt(ctx context.Context, orgID, attemptID, outcome string, code int, reply string, dataSent bool) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var enc []byte
		if reply != "" {
			var err error
			if enc, err = s.crypto.Encrypt(ctx, tx, orgID, reply); err != nil {
				return err
			}
		}
		_, err := tx.Exec(ctx, `UPDATE ext_mail_send_attempts SET outcome = $2, finished_at = now(),
			smtp_code = NULLIF($3,0), reply_enc = $4, data_sent = $5 WHERE id = $1`, attemptID, outcome, code, enc, dataSent)
		return err
	})
}

// ExtSendAttempt is one delivery attempt, for support and tests.
type ExtSendAttempt struct {
	Attempt  int
	Outcome  string
	Code     int
	Reply    string
	DataSent bool
}

// ListExtSendAttempts returns the attempts of one of the caller's sends.
func (s *Store) ListExtSendAttempts(ctx context.Context, orgID, userID, outgoingID string) ([]ExtSendAttempt, error) {
	var out []ExtSendAttempt
	var encs [][]byte
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT a.attempt, a.outcome, coalesce(a.smtp_code,0), a.reply_enc, a.data_sent
			FROM ext_mail_send_attempts a JOIN ext_mail_outgoing o ON o.id = a.outgoing_id
			WHERE a.outgoing_id = $1 AND o.owner_user_id = $2 ORDER BY a.attempt, a.started_at`, outgoingID, userID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var a ExtSendAttempt
			var enc []byte
			if err := rows.Scan(&a.Attempt, &a.Outcome, &a.Code, &enc, &a.DataSent); err != nil {
				return err
			}
			out, encs = append(out, a), append(encs, enc)
		}
		if err := rows.Err(); err != nil {
			return err
		}
		rows.Close()
		for i, enc := range encs {
			if len(enc) > 0 {
				if out[i].Reply, err = s.crypto.Decrypt(ctx, tx, orgID, enc); err != nil {
					return err
				}
			}
		}
		return nil
	})
	return out, err
}

// ExtAmbiguous is a send whose outcome is unknown, for reconciliation.
type ExtAmbiguous struct {
	ID, OrgID, AccountID, OwnerUserID, MessageID string
	DataStartedAt                                time.Time
	CreatedAt                                    time.Time
}

// ListExtAmbiguous returns ambiguous sends the worker may try to settle.
func (s *Store) ListExtAmbiguous(ctx context.Context, limit int) ([]ExtAmbiguous, error) {
	var out []ExtAmbiguous
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id, org_id, account_id, owner_user_id, coalesce(message_id,''), coalesce(data_started_at, created_at), created_at
			FROM ext_mail_outgoing WHERE status = 'ambiguous' ORDER BY created_at LIMIT $1`, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var a ExtAmbiguous
			if err := rows.Scan(&a.ID, &a.OrgID, &a.AccountID, &a.OwnerUserID, &a.MessageID, &a.DataStartedAt, &a.CreatedAt); err != nil {
				return err
			}
			out = append(out, a)
		}
		return rows.Err()
	})
	return out, err
}

// RequeueExtAmbiguous moves an ambiguous send back to the queue (reconciliation
// proved it was not accepted, or the member chose to resend). Returns false if the
// row was no longer ambiguous.
func (s *Store) RequeueExtAmbiguous(ctx context.Context, orgID, id, resolution string) (bool, error) {
	ok := false
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET status = 'queued', resolution = $2, next_attempt_at = now(),
			lease_until = NULL, data_started_at = NULL WHERE id = $1 AND status = 'ambiguous'`, id, resolution)
		ok = err == nil && tag.RowsAffected() == 1
		return err
	})
	return ok, err
}

// ResolveExtOutgoing applies the member's decision on an ambiguous send of THEIRS:
// "resend" (accepting the risk of a duplicate) or "discard".
func (s *Store) ResolveExtOutgoing(ctx context.Context, orgID, userID, id, action string) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var st string
		if err := tx.QueryRow(ctx, `SELECT status FROM ext_mail_outgoing WHERE id = $1 AND owner_user_id = $2 FOR UPDATE`, id, userID).Scan(&st); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		if st != "ambiguous" {
			return ErrExtNotAmbiguous
		}
		switch action {
		case "resend":
			_, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET status = 'queued', resolution = 'user_resend', next_attempt_at = now(),
				lease_until = NULL, data_started_at = NULL WHERE id = $1`, id)
			return err
		case "discard":
			_, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET status = 'discarded', resolution = 'user_discard',
				raw_enc = ''::bytea, rcpts_enc = ''::bytea, lease_until = NULL WHERE id = $1`, id)
			return err
		}
		return errors.New("unknown action")
	})
}

// ErrExtNotAmbiguous is returned when a resolution targets a send that is not ambiguous.
var ErrExtNotAmbiguous = errors.New("send is not awaiting a decision")

// ExpireExtAmbiguous discards ambiguous sends nobody resolved within maxAge (their
// bodies are wiped; the record remains). Returns how many.
func (s *Store) ExpireExtAmbiguous(ctx context.Context, maxAge time.Duration) (int64, error) {
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE ext_mail_outgoing SET status = 'discarded', resolution = 'expired', raw_enc = ''::bytea, rcpts_enc = ''::bytea
			WHERE status = 'ambiguous' AND created_at < now() - $1::interval`, maxAge.String())
		n = tag.RowsAffected()
		return err
	})
	return n, err
}

// GetExtOutgoingStatus reports on one of the caller's queued sends.
func (s *Store) GetExtOutgoingStatus(ctx context.Context, orgID, userID, id string) (*ExtOutgoingStatus, error) {
	st := &ExtOutgoingStatus{}
	var code, res *string
	var pc *int
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `SELECT id, account_id, status, attempts, last_error, sent_at, created_at, provider_code, resolution
			FROM ext_mail_outgoing WHERE id = $1 AND owner_user_id = $2`, id, userID).
			Scan(&st.ID, &st.AccountID, &st.Status, &st.Attempts, &code, &st.SentAt, &st.CreatedAt, &pc, &res)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		return err
	})
	if code != nil {
		st.Error = *code
	}
	if res != nil {
		st.Resolution = *res
	}
	if pc != nil {
		st.ProviderCode = *pc
	}
	return st, err
}

// PruneExtOutgoing removes settled rows older than keep (maintenance).
func (s *Store) PruneExtOutgoing(ctx context.Context, keep time.Duration) (int64, error) {
	var n int64
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `DELETE FROM ext_mail_outgoing WHERE status IN ('sent','failed','discarded') AND created_at < now() - $1::interval`, keep.String())
		n = tag.RowsAffected()
		return err
	})
	return n, err
}

// ExtOutgoingLoad is how much a member has queued/sent recently — the input to the
// send quota.
func (s *Store) ExtOutgoingLoad(ctx context.Context, orgID, userID string, since time.Time) (recent, pending int, err error) {
	err = s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT count(*) FILTER (WHERE created_at >= $2),
				count(*) FILTER (WHERE status IN ('queued','sending'))
			FROM ext_mail_outgoing WHERE owner_user_id = $1`, userID, since).Scan(&recent, &pending)
	})
	return recent, pending, err
}

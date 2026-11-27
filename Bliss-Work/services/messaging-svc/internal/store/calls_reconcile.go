package store

// Lost-webhook reconciliation: finding the participants the roster says are
// connected and the SFU says are not, WITHOUT ever mistaking a connection that
// is merely on its way back for one that is gone.
//
// ── The problem ──────────────────────────────────────────────────────────────
// A departure normally arrives as the SFU's `participant_left` webhook, and
// everything downstream — the empty-call rule, the "busy" status, the stints —
// reads call_participants.left_at. Webhooks are at-least-once but they can also
// be LOST (the receiver was down or redeploying, the SFU's delivery gave up).
// The roster row then stays "connected" for ever: a phantom. It keeps the call
// from ever being seen as empty, so a meeting nobody is in stays LIVE until its
// scheduled end — or for ever, when it has none.
//
// ── What this does, and the rules it will not break ──────────────────────────
// The SFU is consulted as EVIDENCE; the database stays the only place presence
// is decided, and every change is one transaction under a row lock.
//
//  1. Never act on an unknown. If the SFU cannot be asked (error, timeout, not
//     configured) the caller does not call this at all.
//  2. Never act on one observation. The first pass that finds a participant
//     absent only records `sfu_missing_since`. A row is closed only when that
//     marker is older than the reconnect grace AND a fresh listing, taken for
//     this pass, still does not show them. Every join path — a token request, a
//     new SFU session, a pass that finds them present — clears the marker, so a
//     reconnect in flight (the commonest cause of "absent") always wins.
//  3. Only rows the SFU has confirmed once. A row with no session_id was never
//     seen by the SFU (a token minted and unused, or a call that does not run on
//     the SFU at all, like a 1:1), and the SFU's silence about it means nothing.
//  4. Close the ROW, never the call. Ending the meeting stays the empty-call
//     rule's decision, a further full grace after the departure recorded here,
//     so a mistake costs one participant a rejoin, never a meeting.
//  5. Idempotent and replica-safe. The call row is taken FOR UPDATE SKIP LOCKED
//     (a second replica simply skips it) and every UPDATE re-checks the state it
//     was decided on, so repeating a pass, or running two at once, changes
//     nothing the first did not.
//
// It does not re-open rows the SFU lists but the roster has closed: a leave
// request closes the row slightly BEFORE the client drops its SFU connection,
// so a snapshot in that window would resurrect someone who just left. Presence
// is restored by the join paths, which are the evidence of intent.

import (
	"context"
	"errors"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/task-board/messaging-svc/internal/metrics"
)

// ReconcileCandidateLimit bounds how many calls one pass asks the SFU about.
const ReconcileCandidateLimit = 200

// ReconcileCandidates lists LIVE calls that have at least one participant the
// roster counts as connected AND the SFU has confirmed at some point — the only
// calls whose roster the SFU can contradict.
func (s *Store) ReconcileCandidates(ctx context.Context, limit int) ([]string, error) {
	if limit <= 0 {
		limit = ReconcileCandidateLimit
	}
	var ids []string
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		var err error
		ids, err = callIDsTx(ctx, tx, `
			SELECT c.id FROM calls c
			WHERE c.status = 'LIVE'
			  AND EXISTS (
			      SELECT 1 FROM call_participants p
			      WHERE p.call_id = c.id AND p.joined_at IS NOT NULL
			        AND p.left_at IS NULL AND p.session_id IS NOT NULL)
			ORDER BY c.id
			LIMIT $1`, limit)
		return err
	})
	return ids, err
}

// ReconcileResult is what one ReconcilePresence pass did to one call.
type ReconcileResult struct {
	// Skipped: the call was not LIVE or another replica held its lock.
	Skipped bool
	// Kind is the call's kind, for metric labels.
	Kind string
	// Confirmed counts participants found in the SFU whose pending absence was cleared.
	Confirmed int
	// Marked counts participants whose absence was recorded for the first time.
	Marked int
	// Closed are the participants whose row was closed: absent for the full grace.
	Closed []ClosedParticipant
}

// ClosedParticipant is a roster row ReconcilePresence closed.
type ClosedParticipant struct {
	UserID     string
	WasSharing bool
}

// ReconcilePresence compares one call's roster with the identities the SFU
// reports connected in its room, and applies the rules in the file header.
//
// `connected` must come from a successful, fully recognized SFU listing taken
// for THIS pass; identities are compared case-insensitively. Reconciliation
// always waits at least MeetingReconnectGrace, even if a shorter grace is
// configured for the separate empty-call rule.
func (s *Store) ReconcilePresence(
	ctx context.Context, callID string, connected map[string]struct{}, grace time.Duration,
) (*ReconcileResult, error) {
	if grace < MeetingReconnectGrace {
		grace = MeetingReconnectGrace
	}
	res := &ReconcileResult{}
	err := s.withBypass(ctx, func(tx pgx.Tx) error {
		// SKIP LOCKED: another replica is reconciling (or ending) this very call;
		// whatever it decides is as good as ours.
		kerr := tx.QueryRow(ctx, `
			SELECT kind FROM calls WHERE id = $1 AND status = 'LIVE' FOR UPDATE SKIP LOCKED`, callID).
			Scan(&res.Kind)
		if errors.Is(kerr, pgx.ErrNoRows) {
			res.Skipped = true
			return nil
		}
		if kerr != nil {
			return kerr
		}
		rows, err := tx.Query(ctx, `
			SELECT user_id, session_id, sfu_missing_since IS NOT NULL,
			       COALESCE(sfu_missing_since <= now() - $2::interval, false)
			FROM call_participants
			WHERE call_id = $1 AND joined_at IS NOT NULL AND left_at IS NULL
			  AND session_id IS NOT NULL
			ORDER BY user_id
			FOR UPDATE`, callID, grace)
		if err != nil {
			return err
		}
		type row struct {
			user, sid    string
			marked, aged bool
		}
		var present []row
		for rows.Next() {
			var r row
			if err := rows.Scan(&r.user, &r.sid, &r.marked, &r.aged); err != nil {
				rows.Close()
				return err
			}
			present = append(present, r)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}
		for _, r := range present {
			_, inSFU := connected[strings.ToLower(r.user)]
			switch {
			case inSFU:
				if r.marked {
					if _, err := tx.Exec(ctx, `
						UPDATE call_participants SET sfu_missing_since = NULL
						WHERE call_id = $1 AND user_id = $2 AND sfu_missing_since IS NOT NULL`, callID, r.user); err != nil {
						return err
					}
					res.Confirmed++
				}
			case !r.marked:
				// First absence: remember when, change nothing else.
				ct, err := tx.Exec(ctx, `
					UPDATE call_participants SET sfu_missing_since = now()
					WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL AND sfu_missing_since IS NULL`, callID, r.user)
				if err != nil {
					return err
				}
				if ct.RowsAffected() > 0 {
					res.Marked++
				}
			case r.aged:
				// Absent for the whole grace and still absent in this listing.
				// Re-checks everything the decision rested on: still open, same
				// SFU session, marker still there and still old.
				ct, err := tx.Exec(ctx, `
					UPDATE call_participants
					SET left_at = now(), waiting_since = NULL, sfu_missing_since = NULL
					WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL
					  AND session_id = $3
					  AND sfu_missing_since <= now() - $4::interval`, callID, r.user, r.sid, grace)
				if err != nil {
					return err
				}
				if ct.RowsAffected() == 0 {
					continue
				}
				uid := r.user
				wasSharing, err := stopSharesTx(ctx, tx, callID, &uid)
				if err != nil {
					return err
				}
				res.Closed = append(res.Closed, ClosedParticipant{UserID: r.user, WasSharing: wasSharing})
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	if n := len(res.Closed); n > 0 {
		metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupClosed).Add(float64(n))
	}
	return res, nil
}

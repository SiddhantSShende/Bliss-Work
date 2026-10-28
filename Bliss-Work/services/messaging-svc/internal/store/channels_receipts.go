// Per-member read receipts for channels.
//
// A DM asks "has the other person read this", and message_delivery answers it
// with one row per message because there is exactly one other person. A channel
// asks "which of these people has read this", and the answer is a cursor per
// member rather than a row per (message, member) — see 0028 for why the fan-out
// shape was not affordable.
//
// Everything here therefore works in `seq`: MarkChannelRead moves one member's
// cursor forward, and ChannelReadReceipts reads the cursors back and reports
// which of them have reached each message.
package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

// ChannelReadReceiptDTO is one member's confirmation that they have seen one
// message. Mirrors the canonical ChannelReadReceiptDTO contract.
//
// `ReadAt` is the moment that member's cursor last moved, not the moment they
// looked at this particular message — a cursor cannot tell those apart. It is
// the closest honest answer, and it is always at or after the message was sent
// because a cursor only reaches a message by passing it.
type ChannelReadReceiptDTO struct {
	MessageID  string `json:"messageId"`
	ReaderID   string `json:"readerId"`
	ReaderName string `json:"readerName"`
	ReadAt     string `json:"readAt"`
}

// MarkChannelRead moves the caller's read cursor in one channel forward to
// upToSeq. The caller must be a member.
//
// GREATEST rather than an assignment: the cursor only ever moves forward, so
// two of somebody's tabs racing — one showing the newest page, one scrolled
// back — cannot pull it backwards and re-mark read messages as unread.
func (s *Store) MarkChannelRead(
	ctx context.Context, orgID, callerID, channelID string, upToSeq int64,
) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if err := requireChannelMember(ctx, tx, orgID, channelID, callerID); err != nil {
			return err
		}
		// Clamp to what has been sent (see read_ceiling.go): a cursor past the
		// channel's newest seq would mark every future message read and make
		// ChannelReadReceipts report this member as having read messages that
		// did not exist yet. The outer LEAST also pulls an already-corrupted
		// cursor back to the ceiling; for a sane one it changes nothing.
		ceiling, err := channelSeqCeiling(ctx, tx, channelID)
		if err != nil {
			return err
		}
		_, err = tx.Exec(ctx, `
			UPDATE channel_members
			SET last_read_seq = LEAST(GREATEST(last_read_seq, $3), $4),
			    last_read_at  = now()
			WHERE channel_id = $1 AND user_id = $2`,
			channelID, callerID, upToSeq, ceiling)
		return err
	})
}

// ChannelReadReceipts answers, for each of `messageIDs`, which members have read
// that far. The caller must be a member of the channel.
//
// ── What is deliberately NOT reported ───────────────────────────────────────
// A message's own sender is excluded. "You have seen your own message" is not
// information, and including it would make every message read as seen by at
// least one person the moment it was sent.
//
// ── Why one query rather than one per message ───────────────────────────────
// The client asks about a whole page of messages at once, so a query per message
// would be N+1 on a channel's hottest read — the same trap reactionsFor records
// on the reaction side. The join does the whole page in one pass: every member
// whose cursor has reached a message pairs with that message.
func (s *Store) ChannelReadReceipts(
	ctx context.Context, orgID, callerID, channelID string, messageIDs []string,
) ([]ChannelReadReceiptDTO, error) {
	out := []ChannelReadReceiptDTO{}
	if len(messageIDs) == 0 {
		return out, nil
	}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if err := requireChannelMember(ctx, tx, orgID, channelID, callerID); err != nil {
			return err
		}
		// `m.channel_id = $1` is not redundant next to the id list: it is what
		// stops a caller passing message ids from a channel they are not in and
		// reading that channel's membership back out of the receipts.
		rows, err := tx.Query(ctx, `
			SELECT m.id, cm.user_id,
			       COALESCE(NULLIF(up.display_name, ''), up.username, ''),
			       cm.last_read_at
			FROM channel_messages m
			JOIN channel_members cm
			  ON cm.channel_id = m.channel_id
			 AND cm.last_read_seq >= m.seq
			 AND cm.user_id <> m.sender_id
			LEFT JOIN user_projection up ON up.user_id = cm.user_id
			WHERE m.channel_id = $1 AND m.id = ANY($2)
			ORDER BY m.id, cm.last_read_at DESC NULLS LAST`,
			channelID, messageIDs)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var r ChannelReadReceiptDTO
			// last_read_at is nullable for a membership that never read
			// anything — those rows cannot match the cursor join, but the
			// column is still scanned through a pointer rather than assumed.
			var readAt *time.Time
			if err := rows.Scan(&r.MessageID, &r.ReaderID, &r.ReaderName, &readAt); err != nil {
				return err
			}
			if readAt != nil {
				r.ReadAt = readAt.UTC().Format("2006-01-02T15:04:05.000Z")
			}
			out = append(out, r)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

// ── Counts and the Seen / Not Seen lists (sender-only) ────────────────────────
//
// ChannelReadReceipts above answers "which members have read these messages" with
// one row per (message, reader). That is the right shape for a short list of
// names and the wrong one for a badge: a 500-member channel and 100 visible
// messages is up to 50,000 rows to print "Seen by 3". It also cannot answer the
// question people actually ask next — who has NOT seen it — because a cursor
// only knows who has arrived, not who is still on the way. The two reads below
// add exactly those, over the same last_read_seq cursor and with no new storage.
//
// WHO IS ELIGIBLE: every current member of the channel except the message's own
// sender, who is not a reader of their own message. History is visible to all
// members (ChannelMessages applies no join-time filter), so a member who joined
// after the message was sent is eligible for it, and a deactivated account
// (user_projection.active = false) is not: it can no longer read anything, so
// counting it as "not seen yet" would be a permanent, unfixable entry.
//
// WHO MAY ASK: the sender of that message, and nobody else. The web client only
// draws "Seen by" on the caller's own bubbles, and "who has not read my message"
// is information about other people's attention, so the new reads do not offer it
// to every member the way /receipts does. A non-member is refused before
// anything is read (requireChannelMember), exactly like the two reads above.

// ChannelSeenCountDTO is the badge for one of the caller's own messages.
type ChannelSeenCountDTO struct {
	MessageID     string `json:"messageId"`
	SeenCount     int    `json:"seenCount"`
	EligibleCount int    `json:"eligibleCount"`
}

// ChannelSeenMemberDTO is one row of the Seen or Not Seen list.
//
// ReadAt is, for a member who has seen the message, when their read cursor last
// moved — an upper bound on when they saw it (see ChannelReadReceiptDTO.ReadAt),
// empty when it was never recorded, and always empty in the Not Seen list.
type ChannelSeenMemberDTO struct {
	UserID string `json:"userId"`
	Name   string `json:"name"`
	ReadAt string `json:"readAt,omitempty"`
}

// ChannelSeenByDTO is one page of one list for one message, with the totals the
// two lists add up to — so the sheet can say "3 of 12" without paging both.
type ChannelSeenByDTO struct {
	MessageID     string                 `json:"messageId"`
	Status        string                 `json:"status"`
	SeenCount     int                    `json:"seenCount"`
	EligibleCount int                    `json:"eligibleCount"`
	Members       []ChannelSeenMemberDTO `json:"members"`
	HasMore       bool                   `json:"hasMore"`
}

// Seen / Not Seen list selectors.
const (
	SeenByStatusSeen   = "seen"
	SeenByStatusUnseen = "unseen"
)

// seenEligibleJoin is the shared "members of this message's channel who could
// have read it" join. `up.active` is NULL for a member with no projection row yet
// and that is treated as active, matching the rest of the service.
const seenEligibleJoin = `
	JOIN channel_members cm
	  ON cm.channel_id = m.channel_id
	 AND cm.user_id <> m.sender_id
	LEFT JOIN user_projection up ON up.user_id = cm.user_id`

const seenEligibleWhere = ` AND COALESCE(up.active, true)`

// ChannelSeenCounts returns, for each of `messageIDs` that the CALLER sent in this
// channel, how many eligible members have read it and how many are eligible. Ids
// that are not the caller's own messages, or not in this channel, are simply
// absent from the answer rather than refused — the request decorates a list that
// is already on screen — and nothing about them is learned.
func (s *Store) ChannelSeenCounts(
	ctx context.Context, orgID, callerID, channelID string, messageIDs []string,
) ([]ChannelSeenCountDTO, error) {
	out := []ChannelSeenCountDTO{}
	if len(messageIDs) == 0 {
		return out, nil
	}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if err := requireChannelMember(ctx, tx, orgID, channelID, callerID); err != nil {
			return err
		}
		// `m.channel_id = $1` AND `m.sender_id = $3`: the first stops message ids
		// from another channel being counted through this one, the second is the
		// sender-only rule. Both are in the WHERE, not checked afterwards.
		rows, err := tx.Query(ctx, `
			SELECT m.id,
			       COUNT(*) FILTER (WHERE cm.last_read_seq >= m.seq),
			       COUNT(*)
			FROM channel_messages m`+seenEligibleJoin+`
			WHERE m.channel_id = $1 AND m.id = ANY($2) AND m.sender_id = $3`+seenEligibleWhere+`
			GROUP BY m.id`,
			channelID, messageIDs, callerID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var c ChannelSeenCountDTO
			if err := rows.Scan(&c.MessageID, &c.SeenCount, &c.EligibleCount); err != nil {
				return err
			}
			out = append(out, c)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	// A message sent to a channel with nobody else in it has no eligible members,
	// so the join yields no row for it; report it as 0 of 0 rather than omitting
	// it, so the client can tell "nobody to see it" from "not my message".
	have := make(map[string]bool, len(out))
	for _, c := range out {
		have[c.MessageID] = true
	}
	return out, s.fillEmptyAudience(ctx, orgID, channelID, callerID, messageIDs, have, &out)
}

// fillEmptyAudience appends a 0-of-0 count for each of the caller's own messages
// in `messageIDs` that the grouped query had no row for.
func (s *Store) fillEmptyAudience(
	ctx context.Context, orgID, channelID, callerID string, messageIDs []string,
	have map[string]bool, out *[]ChannelSeenCountDTO,
) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT id FROM channel_messages
			WHERE channel_id = $1 AND id = ANY($2) AND sender_id = $3`,
			channelID, messageIDs, callerID)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var id string
			if err := rows.Scan(&id); err != nil {
				return err
			}
			if !have[id] {
				*out = append(*out, ChannelSeenCountDTO{MessageID: id})
			}
		}
		return rows.Err()
	})
}

// ChannelMessageSeenBy returns one page of the Seen or the Not Seen list for one
// of the caller's own messages, plus the totals. The caller must be a member of
// the channel AND the message's sender; a message that is not in this channel is
// ErrNotFound, and one that is someone else's is ErrForbidden.
//
// Seen is newest-first by when the reader caught up; Not Seen is alphabetical so
// a person can find a name. Both break ties on user id, so OFFSET paging never
// skips or repeats a member between pages. One extra row is read to say whether
// another page exists without a second COUNT.
func (s *Store) ChannelMessageSeenBy(
	ctx context.Context, orgID, callerID, channelID, messageID, status string, limit, offset int,
) (ChannelSeenByDTO, error) {
	limit = clampChannelPage(limit)
	offset = clampOffset(offset)
	out := ChannelSeenByDTO{MessageID: messageID, Status: status, Members: []ChannelSeenMemberDTO{}}
	if status != SeenByStatusSeen && status != SeenByStatusUnseen {
		return out, ErrNotFound
	}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		if err := requireChannelMember(ctx, tx, orgID, channelID, callerID); err != nil {
			return err
		}
		var seq int64
		var sender string
		err := tx.QueryRow(ctx,
			`SELECT seq, sender_id FROM channel_messages WHERE id = $1 AND channel_id = $2`,
			messageID, channelID).Scan(&seq, &sender)
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		if sender != callerID {
			return ErrForbidden
		}

		// Totals over everyone eligible, in one pass.
		if err := tx.QueryRow(ctx, `
			SELECT COUNT(*) FILTER (WHERE cm.last_read_seq >= $3), COUNT(*)
			FROM channel_messages m`+seenEligibleJoin+`
			WHERE m.id = $1 AND m.channel_id = $2`+seenEligibleWhere,
			messageID, channelID, seq).Scan(&out.SeenCount, &out.EligibleCount); err != nil {
			return err
		}

		cond, order := `cm.last_read_seq >= $3`, `cm.last_read_at DESC NULLS LAST, cm.user_id`
		if status == SeenByStatusUnseen {
			cond, order = `cm.last_read_seq < $3`, `lower(COALESCE(NULLIF(up.display_name, ''), up.username, '')), cm.user_id`
		}
		rows, err := tx.Query(ctx, `
			SELECT cm.user_id, COALESCE(NULLIF(up.display_name, ''), up.username, ''), cm.last_read_at
			FROM channel_messages m`+seenEligibleJoin+`
			WHERE m.id = $1 AND m.channel_id = $2 AND `+cond+seenEligibleWhere+`
			ORDER BY `+order+`
			LIMIT $4 OFFSET $5`,
			messageID, channelID, seq, limit+1, offset)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var m ChannelSeenMemberDTO
			var readAt *time.Time
			if err := rows.Scan(&m.UserID, &m.Name, &readAt); err != nil {
				return err
			}
			if readAt != nil && status == SeenByStatusSeen {
				m.ReadAt = readAt.UTC().Format("2006-01-02T15:04:05.000Z")
			}
			out.Members = append(out.Members, m)
		}
		return rows.Err()
	})
	if err != nil {
		return ChannelSeenByDTO{}, err
	}
	if len(out.Members) > limit {
		out.HasMore = true
		out.Members = out.Members[:limit]
	}
	return out, nil
}

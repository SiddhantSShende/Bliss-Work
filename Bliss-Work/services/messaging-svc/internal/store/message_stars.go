package store

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

// Starring a message: a personal bookmark, stored per (message, user) in
// `message_stars` (0034). Nobody but the caller can see or change their stars,
// and no event is published — see the migration header.
//
// Authorization is membership of the message's own conversation/channel, checked
// in the same statement that resolves the message, so a caller can neither star
// a message in a chat they are not in nor use the response to learn whether a
// message id exists (both come back as ErrForbidden, exactly as HideMessage and
// HideChannelMessage do).

// starListCap bounds the Starred Messages list. A person's stars in ONE channel
// is a handful in practice; the cap is a backstop against an unbounded read, not
// a page size (the list is not paginated — newest star first).
const starListCap = 200

// SetMessageStar stars (on=true) or unstars a message for the caller.
//
// channel=false resolves the id against DM `messages`, channel=true against
// `channel_messages`. Idempotent both ways: starring twice keeps the original
// timestamp (so the list order does not jump), unstarring a message that was
// never starred succeeds.
//
// Starring a message that was deleted for everyone is refused — there is no
// content to bookmark — but UNstarring one is always allowed, so a star left
// behind by a later deletion can still be removed.
func (s *Store) SetMessageStar(
	ctx context.Context, orgID, callerID, messageID string, channel, on bool,
) error {
	return s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var deleted bool
		var err error
		if channel {
			err = tx.QueryRow(ctx, `
				SELECT m.deleted_for_all_at IS NOT NULL
				FROM channel_messages m
				JOIN channel_members cm
				  ON cm.channel_id = m.channel_id AND cm.user_id = $2
				WHERE m.id = $1 AND m.org_id = $3`,
				messageID, callerID, orgID).Scan(&deleted)
		} else {
			err = tx.QueryRow(ctx, `
				SELECT m.deleted_for_all_at IS NOT NULL
				FROM messages m
				JOIN conversation_members cm
				  ON cm.conversation_id = m.conversation_id AND cm.user_id = $2
				WHERE m.id = $1 AND m.org_id = $3`,
				messageID, callerID, orgID).Scan(&deleted)
		}
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrForbidden
		}
		if err != nil {
			return err
		}

		if !on {
			_, err = tx.Exec(ctx,
				`DELETE FROM message_stars WHERE message_id = $1 AND user_id = $2`,
				messageID, callerID)
			return err
		}
		if deleted {
			return ErrForbidden
		}
		_, err = tx.Exec(ctx, `
			INSERT INTO message_stars (message_id, user_id, org_id)
			VALUES ($1, $2, $3)
			ON CONFLICT (message_id, user_id) DO NOTHING`,
			messageID, callerID, orgID)
		return err
	})
}

// StarredMessageIDs returns the ids the caller has starred in one conversation
// (channel=false) or channel (channel=true), newest star first. Ids only: the
// client already holds the messages it renders, and needs to know which of them
// to mark. Members only.
func (s *Store) StarredMessageIDs(
	ctx context.Context, orgID, callerID, scopeID string, channel bool,
) ([]string, error) {
	out := []string{}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		var rows pgx.Rows
		var err error
		if channel {
			if err := requireChannelMember(ctx, tx, orgID, scopeID, callerID); err != nil {
				return err
			}
			rows, err = tx.Query(ctx, `
				SELECT st.message_id
				FROM message_stars st
				JOIN channel_messages m ON m.id = st.message_id
				WHERE st.user_id = $1 AND m.channel_id = $2
				ORDER BY st.created_at DESC
				LIMIT $3`, callerID, scopeID, starListCap)
		} else {
			var isMember bool
			if err := tx.QueryRow(ctx, `
				SELECT EXISTS (
				  SELECT 1 FROM conversation_members cm
				  JOIN conversations c ON c.id = cm.conversation_id
				  WHERE cm.conversation_id = $1 AND cm.user_id = $2 AND c.org_id = $3)`,
				scopeID, callerID, orgID).Scan(&isMember); err != nil {
				return err
			}
			if !isMember {
				return ErrForbidden
			}
			rows, err = tx.Query(ctx, `
				SELECT st.message_id
				FROM message_stars st
				JOIN messages m ON m.id = st.message_id
				WHERE st.user_id = $1 AND m.conversation_id = $2
				ORDER BY st.created_at DESC
				LIMIT $3`, callerID, scopeID, starListCap)
		}
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var id string
			if err := rows.Scan(&id); err != nil {
				return err
			}
			out = append(out, id)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

// ChannelStarredMessages returns the caller's starred messages in one channel,
// decrypted, newest star first — the Starred Messages section of Channel Info.
//
// The same row shape and the same two exclusions as ChannelMessages (a
// tombstone never ships its body; a message the caller "deleted for me" is
// filtered out rather than flagged), but selected by star rather than by seq
// window, so a star on a message from a year ago comes back without the client
// having to page the whole history to find it. Members only.
func (s *Store) ChannelStarredMessages(
	ctx context.Context, orgID, channelID, callerID string,
) ([]ChannelMessageDTO, error) {
	type raw struct {
		m               ChannelMessageDTO
		created         time.Time
		bodyTxt         *string
		bodyEnc         []byte
		kind            string
		replyToID       *string
		forwardPlatform *string
	}
	var raws []raw
	err := RetryOnSerializationFailure(ctx, 3, func(ctx context.Context) error {
		raws = nil
		tx, err := s.pool.Begin(ctx)
		if err != nil {
			return err
		}
		defer tx.Rollback(ctx)
		if err := setOrgGUC(ctx, tx, orgID); err != nil {
			return err
		}
		if err := requireChannelMember(ctx, tx, orgID, channelID, callerID); err != nil {
			return err
		}

		rows, err := tx.Query(ctx, `
			SELECT m.id, m.channel_id, m.seq, m.sender_id,
			       COALESCE(up.username, ''), COALESCE(up.display_name, ''),
			       m.body, m.body_enc, m.created_at, m.kind, m.is_forward, m.forward_platform,
			       m.pinned_at IS NOT NULL AS pinned, m.reply_to_id
			FROM message_stars st
			JOIN channel_messages m ON m.id = st.message_id
			LEFT JOIN user_projection up ON up.user_id = m.sender_id
			WHERE st.user_id = $1 AND m.channel_id = $2
			  AND m.deleted_for_all_at IS NULL
			  AND NOT EXISTS (
			      SELECT 1 FROM message_hides h
			      WHERE h.message_id = m.id AND h.user_id = $1
			  )
			ORDER BY st.created_at DESC
			LIMIT $3`, callerID, channelID, starListCap)
		if err != nil {
			return err
		}

		// Buffer, close the cursor, THEN warm DEK versions on the same tx (a
		// Query while rows is open would fail with "conn busy").
		for rows.Next() {
			var r raw
			if err := rows.Scan(&r.m.ID, &r.m.ChannelID, &r.m.Seq, &r.m.SenderID,
				&r.m.SenderUsername, &r.m.SenderDisplayName,
				&r.bodyTxt, &r.bodyEnc, &r.created, &r.kind, &r.m.IsForward, &r.forwardPlatform,
				&r.m.Pinned, &r.replyToID); err != nil {
				rows.Close()
				return err
			}
			raws = append(raws, r)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}

		versions := map[int]struct{}{}
		for _, r := range raws {
			if r.bodyEnc == nil {
				continue
			}
			if v, ok := s.crypto.PeekVersion(r.bodyEnc); ok {
				versions[v] = struct{}{}
			}
		}
		if err := s.crypto.WarmVersions(ctx, tx, orgID, versions); err != nil {
			return err
		}
		return tx.Commit(ctx)
	})
	if err != nil {
		return nil, err
	}

	// Decrypt with no open connection at all — see ListChannels' comment.
	result := []ChannelMessageDTO{}
	for _, r := range raws {
		m := r.m
		if r.replyToID != nil {
			m.ReplyToID = *r.replyToID
		}
		if r.forwardPlatform != nil {
			m.ForwardPlatform = *r.forwardPlatform
		}
		if r.bodyEnc != nil {
			dec, derr := s.crypto.DecryptCached(orgID, r.bodyEnc)
			if derr != nil {
				return nil, derr
			}
			m.Body = dec
		} else if r.bodyTxt != nil {
			m.Body = *r.bodyTxt
		}
		if r.kind != MessageKindText {
			m.Kind = r.kind
		}
		m.CreatedAt = r.created.UTC().Format("2006-01-02T15:04:05.000Z")
		result = append(result, m)
	}
	return result, nil
}

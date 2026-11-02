package store

import (
	"context"
	"encoding/base64"
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// Star History: everything the caller has starred, across every DM and channel
// they are still in, newest star first, a page at a time.
//
// message_stars (0034) is the only storage; this file is the read that joins it
// back to the messages. Nothing about a message is copied into the star row, so
// the history always shows the message as it is now — edited state, tombstones and
// attachment references included — and an attachment is still the same
// attachment id the original message carries.
//
// ── What is NOT listed, and why it is decided in SQL ─────────────────────────
// A star can outlive the access that made it useful, so a row is left out of the
// history when the caller could no longer open the message itself:
//   - they are no longer a member of its channel / conversation;
//   - it was deleted for everyone (a tombstone has no content to bookmark);
//   - they "deleted it for me" (message_hides), or they sent it and dismissed it.
// These are the same predicates ChannelMessages and ListMessages apply, so the
// history never shows what the conversation itself would hide. They are in the
// WHERE clause that also carries the keyset and the LIMIT, NOT filtered out of a
// page afterwards: filtering after the limit would hand back short pages (or an
// empty one with more behind it) and make "load more" unreliable.
//
// The star row itself is kept, so regaining access (re-joining a channel) brings
// the star back, and the caller can always unstar from the conversation.

// Page sizes for Star History.
const (
	DefaultStarHistoryPage = 30
	MaxStarHistoryPage     = 100
)

// ErrBadStarCursor reports a page cursor that this server did not issue.
var ErrBadStarCursor = errors.New("invalid star history cursor")

// Message source of one history entry.
const (
	StarKindDM      = "dm"
	StarKindChannel = "channel"
)

// StarredMessageDTO is one entry of the caller's Star History: the message as it
// is now, who sent it, where it lives, and when the CALLER starred it.
//
// `ConversationID`+`PeerID` identify a DM entry, `ChannelID` a channel entry;
// `ScopeName` is the channel's name or the other person's name, whichever the
// entry belongs to, so the list can say where each one came from without a
// second lookup.
type StarredMessageDTO struct {
	MessageID         string `json:"messageId"`
	Kind              string `json:"kind"`
	StarredAt         string `json:"starredAt"`
	ConversationID    string `json:"conversationId,omitempty"`
	PeerID            string `json:"peerId,omitempty"`
	ChannelID         string `json:"channelId,omitempty"`
	ScopeName         string `json:"scopeName"`
	Seq               int64  `json:"seq"`
	SenderID          string `json:"senderId"`
	SenderUsername    string `json:"senderUsername"`
	SenderDisplayName string `json:"senderDisplayName"`
	Body              string `json:"body"`
	MessageKind       string `json:"messageKind,omitempty"`
	CreatedAt         string `json:"createdAt"`
	ReplyToID         string `json:"replyToId,omitempty"`
	IsForward         bool   `json:"isForward,omitempty"`
}

// StarHistoryPage is one page, and where the next one starts ("" = no more).
type StarHistoryPage struct {
	Items      []StarredMessageDTO `json:"items"`
	NextCursor string              `json:"nextCursor,omitempty"`
}

const starTimeFormat = "2006-01-02T15:04:05.000Z"

// A cursor is the (starred_at, message_id) of the last row served, so the next page
// is "strictly after that pair": stable when two stars share a timestamp (the id
// breaks the tie), and unaffected by stars added or removed meanwhile (a keyset
// cannot skip or repeat a row the way an offset does).
func encodeStarCursor(at time.Time, id string) string {
	return base64.RawURLEncoding.EncodeToString([]byte(at.UTC().Format(time.RFC3339Nano) + "|" + id))
}

func decodeStarCursor(c string) (time.Time, string, error) {
	raw, err := base64.RawURLEncoding.DecodeString(c)
	if err != nil {
		return time.Time{}, "", ErrBadStarCursor
	}
	ts, id, ok := strings.Cut(string(raw), "|")
	if !ok {
		return time.Time{}, "", ErrBadStarCursor
	}
	at, err := time.Parse(time.RFC3339Nano, ts)
	if err != nil {
		return time.Time{}, "", ErrBadStarCursor
	}
	if _, err := uuid.Parse(id); err != nil {
		return time.Time{}, "", ErrBadStarCursor
	}
	return at, id, nil
}

type starKey struct {
	id        string
	at        time.Time
	isChannel bool
}

// StarredMessages returns one page of the CALLER's Star History. There is no way
// to ask for anyone else's: the user comes from the verified token and every
// predicate below is `user_id = caller`.
func (s *Store) StarredMessages(
	ctx context.Context, orgID, callerID string, limit int, cursor string,
) (StarHistoryPage, error) {
	if limit <= 0 {
		limit = DefaultStarHistoryPage
	}
	if limit > MaxStarHistoryPage {
		limit = MaxStarHistoryPage
	}
	var (
		after   *time.Time
		afterID *string
	)
	if cursor != "" {
		at, id, err := decodeStarCursor(cursor)
		if err != nil {
			return StarHistoryPage{}, err
		}
		after, afterID = &at, &id
	}

	page := StarHistoryPage{Items: []StarredMessageDTO{}}
	// Raw ciphertext per message id, decrypted AFTER the tx below commits —
	// see warmMessageBodyVersions' doc comment. Body is left "" by both the
	// channel and DM branches inside the tx; populated from these maps once
	// the pooled connection is released.
	bodyEncByID := map[string][]byte{}
	bodyTxtByID := map[string]*string{}
	err := s.withOrg(ctx, orgID, func(tx pgx.Tx) error {
		// 1. The page of star keys, with every access/visibility rule applied here.
		rows, err := tx.Query(ctx, `
			SELECT st.message_id, st.created_at, (cmsg.id IS NOT NULL) AS is_channel
			FROM message_stars st
			LEFT JOIN channel_messages cmsg ON cmsg.id = st.message_id AND cmsg.org_id = $2
			LEFT JOIN channel_members chm
			       ON chm.channel_id = cmsg.channel_id AND chm.user_id = $1
			LEFT JOIN messages dmsg ON dmsg.id = st.message_id AND dmsg.org_id = $2
			LEFT JOIN conversation_members dcm
			       ON dcm.conversation_id = dmsg.conversation_id AND dcm.user_id = $1
			WHERE st.user_id = $1
			  AND (
			        (cmsg.id IS NOT NULL AND chm.user_id IS NOT NULL
			         AND cmsg.deleted_for_all_at IS NULL)
			     OR (dmsg.id IS NOT NULL AND dcm.user_id IS NOT NULL
			         AND dmsg.deleted_for_all_at IS NULL
			         AND (dmsg.sender_id <> $1 OR dmsg.sender_dismissed_at IS NULL))
			  )
			  AND NOT EXISTS (
			      SELECT 1 FROM message_hides h
			      WHERE h.message_id = st.message_id AND h.user_id = $1
			  )
			  AND ($3::timestamptz IS NULL OR (st.created_at, st.message_id) < ($3, $4::uuid))
			ORDER BY st.created_at DESC, st.message_id DESC
			LIMIT $5`, callerID, orgID, after, afterID, limit+1)
		if err != nil {
			return err
		}
		var keys []starKey
		for rows.Next() {
			var k starKey
			if err := rows.Scan(&k.id, &k.at, &k.isChannel); err != nil {
				rows.Close()
				return err
			}
			keys = append(keys, k)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return err
		}
		if len(keys) > limit {
			keys = keys[:limit]
			last := keys[len(keys)-1]
			page.NextCursor = encodeStarCursor(last.at, last.id)
		}
		if len(keys) == 0 {
			return nil
		}

		var chanIDs, dmIDs []string
		for _, k := range keys {
			if k.isChannel {
				chanIDs = append(chanIDs, k.id)
			} else {
				dmIDs = append(dmIDs, k.id)
			}
		}

		byID := map[string]StarredMessageDTO{}
		people := map[string]struct{}{}

		// 2a. Channel messages, with the channel's name.
		if len(chanIDs) > 0 {
			crow, err := tx.Query(ctx, `
				SELECT m.id, m.channel_id, c.name, m.seq, m.sender_id, m.body, m.body_enc,
				       m.created_at, m.kind, m.is_forward, m.reply_to_id
				FROM channel_messages m
				JOIN channels c ON c.id = m.channel_id
				WHERE m.id = ANY($1)`, chanIDs)
			if err != nil {
				return err
			}
			type rawCh struct {
				d       StarredMessageDTO
				bodyTxt *string
				bodyEnc []byte
				created time.Time
				kind    string
				reply   *string
			}
			var raws []rawCh
			for crow.Next() {
				var r rawCh
				if err := crow.Scan(&r.d.MessageID, &r.d.ChannelID, &r.d.ScopeName, &r.d.Seq, &r.d.SenderID,
					&r.bodyTxt, &r.bodyEnc, &r.created, &r.kind, &r.d.IsForward, &r.reply); err != nil {
					crow.Close()
					return err
				}
				raws = append(raws, r)
			}
			crow.Close()
			if err := crow.Err(); err != nil {
				return err
			}
			for _, r := range raws {
				d := r.d
				d.Kind = StarKindChannel
				bodyEncByID[d.MessageID] = r.bodyEnc
				bodyTxtByID[d.MessageID] = r.bodyTxt
				if r.kind != MessageKindText {
					d.MessageKind = r.kind
				}
				if r.reply != nil {
					d.ReplyToID = *r.reply
				}
				d.CreatedAt = r.created.UTC().Format(starTimeFormat)
				byID[d.MessageID] = d
				people[d.SenderID] = struct{}{}
			}
		}

		// 2b. DM messages, through the same column list and decrypt the conversation view uses.
		if len(dmIDs) > 0 {
			drow, err := tx.Query(ctx, `
				SELECT`+messageColumns+`
				FROM messages m`+messageDeliveryJoin+`
				WHERE m.id = ANY($1)`, dmIDs)
			if err != nil {
				return err
			}
			var raws []rawMessage
			for drow.Next() {
				r, err := scanRawMessage(drow)
				if err != nil {
					drow.Close()
					return err
				}
				raws = append(raws, r)
			}
			drow.Close()
			if err := drow.Err(); err != nil {
				return err
			}
			convs := make([]string, 0, len(raws))
			for _, r := range raws {
				m := r.m
				d := StarredMessageDTO{
					MessageID:      m.ID,
					Kind:           StarKindDM,
					ConversationID: m.ConversationID,
					Seq:            m.Seq,
					SenderID:       m.SenderID,
					MessageKind:    m.Kind,
					CreatedAt:      m.CreatedAt,
					ReplyToID:      m.ReplyToID,
					IsForward:      m.IsForward,
				}
				// DM star keys are already filtered to deleted_for_all_at IS
				// NULL above, so every row here has a real body to decrypt —
				// same precondition starBody's doc comment relies on.
				bodyEncByID[d.MessageID] = r.bodyEnc
				bodyTxtByID[d.MessageID] = r.bodyTxt
				byID[d.MessageID] = d
				convs = append(convs, m.ConversationID)
				people[d.SenderID] = struct{}{}
			}
			// The other person in each conversation names the entry.
			prow, err := tx.Query(ctx, `
				SELECT conversation_id, user_id FROM conversation_members
				WHERE conversation_id = ANY($1) AND user_id <> $2`, convs, callerID)
			if err != nil {
				return err
			}
			peerOf := map[string]string{}
			for prow.Next() {
				var conv, uid string
				if err := prow.Scan(&conv, &uid); err != nil {
					prow.Close()
					return err
				}
				peerOf[conv] = uid
				people[uid] = struct{}{}
			}
			prow.Close()
			if err := prow.Err(); err != nil {
				return err
			}
			for id, d := range byID {
				if d.Kind == StarKindDM {
					d.PeerID = peerOf[d.ConversationID]
					byID[id] = d
				}
			}
		}

		// 3. Names, for every sender and DM peer on this page, in one query.
		ids := make([]string, 0, len(people))
		for id := range people {
			ids = append(ids, id)
		}
		type nm struct{ username, display string }
		names := map[string]nm{}
		nrow, err := tx.Query(ctx, `
			SELECT user_id, COALESCE(username, ''), COALESCE(display_name, '')
			FROM user_projection WHERE user_id = ANY($1)`, ids)
		if err != nil {
			return err
		}
		for nrow.Next() {
			var id string
			var n nm
			if err := nrow.Scan(&id, &n.username, &n.display); err != nil {
				nrow.Close()
				return err
			}
			names[id] = n
		}
		nrow.Close()
		if err := nrow.Err(); err != nil {
			return err
		}

		// 4. Assemble in page order. A key whose message vanished between the two
		// reads (a concurrent hard delete) is skipped rather than failing the page.
		for _, k := range keys {
			d, ok := byID[k.id]
			if !ok {
				continue
			}
			d.StarredAt = k.at.UTC().Format(starTimeFormat)
			sn := names[d.SenderID]
			d.SenderUsername, d.SenderDisplayName = sn.username, sn.display
			if d.Kind == StarKindDM {
				pn := names[d.PeerID]
				d.ScopeName = firstNonEmpty(pn.display, pn.username)
			}
			page.Items = append(page.Items, d)
		}

		// Warm every DEK version this page needs while the tx (and its pooled
		// connection) is still open; every body below decrypts after commit
		// with no connection held — see warmMessageBodyVersions' doc comment.
		versions := map[int]struct{}{}
		for _, enc := range bodyEncByID {
			if v, ok := s.crypto.PeekVersion(enc); ok {
				versions[v] = struct{}{}
			}
		}
		return s.crypto.WarmVersions(ctx, tx, orgID, versions)
	})
	if err != nil {
		return StarHistoryPage{}, err
	}

	for i := range page.Items {
		id := page.Items[i].MessageID
		if enc := bodyEncByID[id]; enc != nil {
			dec, derr := s.crypto.DecryptCached(orgID, enc)
			if derr != nil {
				return StarHistoryPage{}, derr
			}
			page.Items[i].Body = dec
		} else if txt := bodyTxtByID[id]; txt != nil {
			page.Items[i].Body = *txt
		}
	}
	return page, nil
}

func firstNonEmpty(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

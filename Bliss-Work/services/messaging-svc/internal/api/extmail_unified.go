// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2
//
// Intentionally retained for future Google/Microsoft SSO email integration.
// External Mail is temporarily disabled.
// DO NOT DELETE as dead code.
// DO NOT REMOVE associated services, interfaces, models, routes,
// migrations, or frontend components.
// Reactivation requires approved External Mail V2 implementation.
// See docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.

package api

import (
	"encoding/json"
	"net/http"
	"sort"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

// The unified mailbox: BlissWork's own mail (INTERNAL) and members' connected
// mailboxes (EXTERNAL) in one newest-first listing.
//
// The two are NOT forced into one storage model — they have different owners and
// different rules — so this endpoint merges two independent keyset streams. Every
// row says which it came from (`source`), decided by which table it was read from.

// UnifiedItem is one row of the merged listing.
type UnifiedItem struct {
	Source         string  `json:"source"` // INTERNAL | EXTERNAL
	ID             string  `json:"id"`     // internal: the mail id; external: the external message id
	Folder         string  `json:"folder"`
	Subject        string  `json:"subject"`
	Snippet        string  `json:"snippet"`
	From           extAddr `json:"from"`
	At             string  `json:"at"` // RFC 3339
	IsRead         bool    `json:"isRead"`
	IsStarred      bool    `json:"isStarred"`
	HasAttachments bool    `json:"hasAttachments"`
	// External only.
	AccountID    string `json:"accountId,omitempty"`
	AccountEmail string `json:"accountEmail,omitempty"`
	// Internal only: the counterparty on the row.
	PeerUserID *string `json:"peerUserId,omitempty"`

	at  time.Time
	pos string // cursor that resumes AFTER this row, on its own stream
}

type unifiedCursor struct {
	I     string           `json:"i,omitempty"` // internal feed cursor
	IDone bool             `json:"id,omitempty"`
	E     *store.ExtCursor `json:"e,omitempty"`
	EDone bool             `json:"ed,omitempty"`
}

const maxInternalScanPages = 5

func splitPreview(p string) (subject, snippet string) {
	if i := strings.Index(p, " — "); i >= 0 {
		return p[:i], p[i+len(" — "):]
	}
	return p, ""
}

// internalWants applies the folder semantics the mail UI already uses over the
// MAIL feed: Inbox = rows the caller did not send, Sent = rows they did (the
// author's row carries a status badge; recipients' rows do not).
func internalWants(folder string, it store.InboxItemDTO) bool {
	outgoing := it.StatusBadge != nil
	switch folder {
	case "inbox", "":
		return !outgoing
	case "sent":
		return outgoing
	case "trash":
		return true
	}
	return false
}

// fetchInternal reads up to `want` matching internal rows after the cursor.
// more reports whether older internal rows may remain; frontier is the time of
// the last row examined (a lower bound on what this stream has revealed).
func (s *Server) fetchInternal(r *http.Request, folder, q string, unread bool, cursor string, want int, claims *auth.Claims) (items []UnifiedItem, more bool, frontier time.Time, err error) {
	if folder == "archive" {
		return nil, false, time.Time{}, nil
	}
	if folder == "drafts" {
		if cursor != "" { // drafts are one unpaged listing; nothing follows the first page
			return nil, false, time.Time{}, nil
		}
		drafts, derr := s.store.ListMailDrafts(r.Context(), claims.OrgID, claims.UserID)
		if derr != nil {
			return nil, false, time.Time{}, derr
		}
		for _, d := range drafts {
			sub, snip := splitPreview(d.Preview)
			at, _ := time.Parse(time.RFC3339Nano, d.UpdatedAt)
			it := UnifiedItem{Source: store.SourceInternal, ID: d.MailID, Folder: "drafts", Subject: sub, Snippet: snip,
				At: d.UpdatedAt, IsRead: true, HasAttachments: d.AttachmentCount > 0, at: at}
			if q != "" && !strings.Contains(strings.ToLower(it.Subject+" "+it.Snippet), q) {
				continue
			}
			items = append(items, it)
		}
		return items, false, time.Time{}, nil
	}

	deleted := folder == "trash"
	cur := cursor
	for pages := 0; pages < maxInternalScanPages && len(items) < want; pages++ {
		page, perr := s.store.ListInbox(r.Context(), claims.OrgID, claims.UserID, "", cur, 50, []string{"MAIL"}, deleted)
		if perr != nil {
			return nil, false, time.Time{}, perr
		}
		for _, it := range page.Items {
			at, _ := time.Parse(time.RFC3339Nano, it.LastEventAt)
			frontier = at
			if !internalWants(folder, it) || (unread && it.UnreadCount == 0) {
				continue
			}
			sub, snip := splitPreview(it.Preview)
			if q != "" && !strings.Contains(strings.ToLower(it.Preview), q) {
				continue
			}
			name := ""
			if it.PeerUsername != nil {
				name = *it.PeerUsername
			}
			f := folder
			if f == "" {
				f = "inbox"
				if it.StatusBadge != nil {
					f = "sent"
				}
			}
			items = append(items, UnifiedItem{Source: store.SourceInternal, ID: it.RefID, Folder: f, Subject: sub, Snippet: snip,
				From: extAddr{Name: name}, At: it.LastEventAt, IsRead: it.UnreadCount == 0, PeerUserID: it.PeerUserID,
				at: at, pos: store.InboxCursorFor(it.LastEventAt, it.RefID)})
		}
		if page.NextCursor == nil {
			return items, false, frontier, nil
		}
		cur = *page.NextCursor
		more = true
	}
	return items, more, frontier, nil
}

// listUnifiedMail serves GET /api/v1/mail/unified
// ?source=all|internal|external &folder= &accountId= &q= &unread= &cursor= &limit=
func (s *Server) listUnifiedMail(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	qs := r.URL.Query()
	source := strings.ToLower(qs.Get("source"))
	if source == "" {
		source = "all"
	}
	if source != "all" && source != "internal" && source != "external" {
		writeErrR(w, r, http.StatusBadRequest, "source must be all, internal or external")
		return
	}
	folder := qs.Get("folder")
	if folder == "" {
		folder = "inbox"
	}
	if !extFolders[folder] {
		writeErrR(w, r, http.StatusBadRequest, "unknown folder")
		return
	}
	acct := qs.Get("accountId")
	if acct != "" && !validUUID(acct) {
		writeErrR(w, r, http.StatusBadRequest, "invalid accountId")
		return
	}
	query := strings.ToLower(strings.TrimSpace(qs.Get("q")))
	if len(query) > 200 {
		writeErrR(w, r, http.StatusBadRequest, "query too long")
		return
	}
	unread := isTruthyParam(qs, "unread")
	limit := extLimit(r, 30, 100)

	var cur unifiedCursor
	if raw := qs.Get("cursor"); raw != "" {
		b, err := decodeB64(raw)
		if err != nil || json.Unmarshal(b, &cur) != nil || (cur.E != nil && !validUUID(cur.E.ID)) {
			writeErrR(w, r, http.StatusBadRequest, "invalid cursor")
			return
		}
	}
	// An account filter is an external concept: it excludes internal mail.
	wantInternal := (source == "all" || source == "internal") && !cur.IDone && acct == ""
	wantExternal := (source == "all" || source == "external") && !cur.EDone && s.ext != nil

	var internal, external []UnifiedItem
	var iMore, eMore bool
	var iFrontier time.Time
	var eFrontier time.Time

	if wantInternal {
		var err error
		internal, iMore, iFrontier, err = s.fetchInternal(r, folder, query, unread, cur.I, limit, claims)
		if err != nil {
			s.mapErrR(w, r, err)
			return
		}
	}
	if wantExternal {
		// "drafts" on the provider side is its own Drafts folder, mirrored like any other.
		items, next, err := s.store.ListExtMessages(r.Context(), claims.OrgID, claims.UserID,
			store.ExtListFilter{Folder: folder, AccountID: acct, UnreadOnly: unread, Query: query}, cur.E, limit)
		if err != nil {
			s.extErr(w, r, err)
			return
		}
		for _, m := range items {
			external = append(external, UnifiedItem{
				Source: store.SourceExternal, ID: m.ID, Folder: m.FolderRole, Subject: m.Subject, Snippet: m.Snippet,
				From: extAddr{Name: m.From.Name, Address: m.From.Address}, At: m.ReceivedAt.UTC().Format(time.RFC3339Nano),
				IsRead: m.IsRead, IsStarred: m.IsStarred, HasAttachments: m.HasAttachments,
				AccountID: m.AccountID, AccountEmail: m.AccountEmail, at: m.ReceivedAt,
				pos: string(jsonBytes(store.ExtCursor{At: m.ReceivedAt, ID: m.ID}))})
		}
		eMore = next != nil
		if len(items) > 0 {
			eFrontier = items[len(items)-1].ReceivedAt
		}
	}

	merged := append(append([]UnifiedItem{}, internal...), external...)
	sort.SliceStable(merged, func(i, j int) bool {
		if !merged[i].at.Equal(merged[j].at) {
			return merged[i].at.After(merged[j].at)
		}
		return merged[i].ID > merged[j].ID
	})
	// A stream that has more rows than it showed has only revealed mail down to its
	// frontier. Anything older than the NEWEST such frontier could be preceded by an
	// unseen row of that stream, so it must wait for the next page.
	var floor time.Time
	if iMore && iFrontier.After(floor) {
		floor = iFrontier
	}
	if eMore && eFrontier.After(floor) {
		floor = eFrontier
	}
	out := make([]UnifiedItem, 0, limit)
	for _, it := range merged {
		if len(out) == limit || (!floor.IsZero() && it.at.Before(floor)) {
			break
		}
		out = append(out, it)
	}
	// Resume each stream after the last row of ITS OWN that was emitted.
	next := unifiedCursor{I: cur.I, IDone: cur.IDone || !wantInternal && source != "external", E: cur.E, EDone: cur.EDone || !wantExternal && source != "internal"}
	lastI, lastE := "", ""
	emittedI, emittedE := 0, 0
	for _, it := range out {
		if it.Source == store.SourceInternal {
			lastI, emittedI = it.pos, emittedI+1
		} else {
			lastE, emittedE = it.pos, emittedE+1
		}
	}
	if emittedI > 0 {
		next.I = lastI
	}
	if emittedE > 0 {
		var ec store.ExtCursor
		_ = json.Unmarshal([]byte(lastE), &ec)
		next.E = &ec
	}
	internalLeft := wantInternal && (iMore || emittedI < len(internal))
	externalLeft := wantExternal && (eMore || emittedE < len(external))
	next.IDone = !internalLeft && (wantInternal || next.IDone)
	next.EDone = !externalLeft && (wantExternal || next.EDone)

	resp := map[string]any{"items": out, "nextCursor": nil}
	if internalLeft || externalLeft || (len(out) == limit && len(merged) > len(out)) {
		resp["nextCursor"] = encodeB64(jsonBytes(next))
	}
	writeJSON(w, http.StatusOK, resp)
}

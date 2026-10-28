package api

import (
	"net/http"
	"strings"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

// listChannelSeenCounts serves GET /api/v1/channels/{id}/receipts/summary?messageIds=…
//
// The badge read for "Seen by N": one small row per message the CALLER sent, with
// how many eligible members have read it and how many are eligible, instead of
// the one-row-per-reader answer /receipts gives. Ids that are not the caller's
// own messages are left out of the answer (see store.ChannelSeenCounts).
//
// Bounded at MaxMessagePageSize ids, and malformed ids are dropped rather than
// refused, for the same reasons as listChannelReadReceipts.
func (s *Server) listChannelSeenCounts(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	raw := strings.Split(r.URL.Query().Get("messageIds"), ",")
	ids := make([]string, 0, len(raw))
	for _, id := range raw {
		id = strings.TrimSpace(id)
		if validUUID(id) {
			ids = append(ids, id)
		}
		if len(ids) == MaxMessagePageSize {
			break
		}
	}
	out, err := s.store.ChannelSeenCounts(r.Context(), claims.OrgID, claims.UserID, channelID, ids)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// listChannelMessageSeenBy serves
// GET /api/v1/channels/{id}/messages/{messageId}/seen-by?status=seen|unseen&limit=&offset=
//
// One page of the Seen or the Not Seen Yet list for one of the caller's own
// messages, with the totals. `status` is required and must be one of the two
// values: an unknown one is a 400, not a silent default, because answering the
// wrong list would show the sender the opposite of the truth.
//
// The caller must be a member of the channel and the message's sender (see
// store.ChannelMessageSeenBy for the order of the checks and what each refuses).
func (s *Server) listChannelMessageSeenBy(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	messageID := chi.URLParam(r, "messageId")
	if !validUUID(channelID) || !validUUID(messageID) {
		writeErr(w, http.StatusBadRequest, "invalid id")
		return
	}
	status := r.URL.Query().Get("status")
	if status != store.SeenByStatusSeen && status != store.SeenByStatusUnseen {
		writeErr(w, http.StatusBadRequest, "status must be seen or unseen")
		return
	}
	limit, offset := pageOffsetParams(r)
	out, err := s.store.ChannelMessageSeenBy(
		r.Context(), claims.OrgID, claims.UserID, channelID, messageID, status, limit, offset,
	)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

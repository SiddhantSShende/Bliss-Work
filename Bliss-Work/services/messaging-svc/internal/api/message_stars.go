package api

import (
	"errors"
	"net/http"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

// Starring messages — a personal bookmark. See migrations/0034_message_stars.sql
// and store/message_stars.go for the model and the authorization rule.
//
// The verb pair on one URL (PUT = star, DELETE = unstar) is the same shape as
// reactions and pins, for the same reason: a double-tap or a retried request is
// idempotent at the HTTP layer and not only in SQL. Everything is scoped to the
// CALLER (claims.UserID): there is no way to name another user's stars.

// setMessageStar serves PUT/DELETE /api/v1/messages/{id}/star (a DM message).
func (s *Server) setMessageStar(w http.ResponseWriter, r *http.Request) {
	s.setStar(w, r, false)
}

// setChannelMessageStar serves PUT/DELETE /api/v1/channel-messages/{id}/star.
func (s *Server) setChannelMessageStar(w http.ResponseWriter, r *http.Request) {
	s.setStar(w, r, true)
}

func (s *Server) setStar(w http.ResponseWriter, r *http.Request, channel bool) {
	claims, _ := auth.FromContext(r.Context())
	msgID := chi.URLParam(r, "id")
	if !validUUID(msgID) {
		writeErr(w, http.StatusBadRequest, "invalid message id")
		return
	}
	on := r.Method == http.MethodPut
	if err := s.store.SetMessageStar(r.Context(), claims.OrgID, claims.UserID, msgID, channel, on); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// listConversationStars serves GET /api/v1/conversations/{id}/stars — the
// message ids the caller has starred in one DM, as a JSON array of strings.
func (s *Server) listConversationStars(w http.ResponseWriter, r *http.Request) {
	s.listStars(w, r, false)
}

// listChannelStars serves GET /api/v1/channels/{id}/stars — the same for a
// channel the caller belongs to.
func (s *Server) listChannelStars(w http.ResponseWriter, r *http.Request) {
	s.listStars(w, r, true)
}

func (s *Server) listStars(w http.ResponseWriter, r *http.Request, channel bool) {
	claims, _ := auth.FromContext(r.Context())
	scopeID := chi.URLParam(r, "id")
	if !validUUID(scopeID) {
		writeErr(w, http.StatusBadRequest, "invalid id")
		return
	}
	ids, err := s.store.StarredMessageIDs(r.Context(), claims.OrgID, claims.UserID, scopeID, channel)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, ids)
}

// listChannelStarred serves GET /api/v1/channels/{id}/starred — the caller's
// starred messages in a channel, decrypted, newest star first (the same message
// shape as GET /channels/{id}/messages).
func (s *Server) listChannelStarred(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	out, err := s.store.ChannelStarredMessages(r.Context(), claims.OrgID, channelID, claims.UserID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// listStarredMessages serves GET /api/v1/stars?limit=&cursor= — the caller's Star
// History across every DM and channel they are in, newest star first.
//
// The user is the authenticated caller and nothing else: there is no user, scope or
// "star owner" parameter to tamper with, so one person's history cannot be read
// through another's token. `cursor` is the opaque `nextCursor` of the previous page;
// one this server did not issue is a 400. `limit` is clamped, and an unparseable one
// falls back to the default (the same leniency as the other listings).
func (s *Server) listStarredMessages(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	limit := limitParam(r, store.DefaultStarHistoryPage, store.MaxStarHistoryPage)
	out, err := s.store.StarredMessages(r.Context(), claims.OrgID, claims.UserID, limit, r.URL.Query().Get("cursor"))
	if errors.Is(err, store.ErrBadStarCursor) {
		writeErr(w, http.StatusBadRequest, "invalid cursor")
		return
	}
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, out)
}

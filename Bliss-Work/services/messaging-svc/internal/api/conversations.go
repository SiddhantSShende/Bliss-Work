package api

import (
	"encoding/json"
	"net/http"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
)

type openConversationReq struct {
	PeerID string `json:"peerId"`
}

// openConversation opens the 1:1 conversation with `peerId` WITHOUT sending
// anything, so "message this person" can navigate straight to an empty thread.
// See store.OpenConversation for why the app previously had to send a greeting.
func (s *Server) openConversation(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req openConversationReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.PeerID) {
		writeErr(w, http.StatusBadRequest, "peerId required")
		return
	}
	if req.PeerID == claims.UserID {
		writeErr(w, http.StatusBadRequest, "cannot open a conversation with yourself")
		return
	}
	convID, err := s.store.OpenConversation(r.Context(), claims.OrgID, claims.UserID, req.PeerID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	// 200, not 201: the conversation may well have already existed, and the
	// caller cannot tell the difference (nor should it care).
	writeJSON(w, http.StatusOK, map[string]string{"conversationId": convID})
}

// openSelfChat opens-or-creates the caller's Notes-to-Self conversation and
// returns its id. Mirrors openConversation's shape exactly, with no body: the
// peer is always the caller, so there is nothing for a client to supply. See
// store.OpenSelfChat for why this is a dedicated entry point rather than
// openConversation with peerId == self.
func (s *Server) openSelfChat(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convID, err := s.store.OpenSelfChat(r.Context(), claims.OrgID, claims.UserID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	// 200, not 201: this may well have already existed — see openConversation.
	writeJSON(w, http.StatusOK, map[string]string{"conversationId": convID})
}

type shareTaskToSelfChatReq struct {
	TaskID      string `json:"taskId"`
	Body        string `json:"body"`
	ClientMsgID string `json:"clientMsgId"`
	// ReplyToID quotes another message in the caller's self-chat ("" = none).
	ReplyToID string `json:"replyToId"`
}

// shareTaskToSelfChat serves the "Share to Notes to Self" action on a task
// card. taskId is opaque here — task-svc owns the task and its authorization;
// this only checks that it looks like an id, the same trust boundary
// task_discussions.go's taskId already crosses. See store.ShareTaskToSelfChat
// for why no task-existence/membership check belongs in messaging-svc.
func (s *Server) shareTaskToSelfChat(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req shareTaskToSelfChatReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.TaskID) || req.Body == "" || !validUUID(req.ClientMsgID) {
		writeErr(w, http.StatusBadRequest, "taskId, body, clientMsgId required")
		return
	}
	if !validMessageBody(req.Body) {
		writeErr(w, http.StatusBadRequest, errBodyTooLong)
		return
	}
	if req.ReplyToID != "" && !validUUID(req.ReplyToID) {
		writeErr(w, http.StatusBadRequest, "invalid replyToId")
		return
	}
	res, err := s.store.ShareTaskToSelfChat(r.Context(), claims.OrgID, claims.UserID, req.TaskID, req.Body, req.ClientMsgID, req.ReplyToID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, res)
}

func (s *Server) listConversations(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convs, err := s.store.ListConversations(r.Context(), claims.OrgID, claims.UserID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, convs)
}

// unreadCounts serves GET /api/v1/unread-counts — the sidebar badge totals
// (conversations/channels/inbox-peers) in one round trip, without the
// caller having to fetch and sum the full lists.
func (s *Server) unreadCounts(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	counts, err := s.store.UnreadCounts(r.Context(), claims.OrgID, claims.UserID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, counts)
}

func (s *Server) clearConversation(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convID := chi.URLParam(r, "id")
	if !validUUID(convID) {
		writeErr(w, http.StatusBadRequest, "invalid conversation id")
		return
	}
	if err := s.store.ClearConversation(r.Context(), claims.OrgID, claims.UserID, convID); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

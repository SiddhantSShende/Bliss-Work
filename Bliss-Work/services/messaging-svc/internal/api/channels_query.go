package api

import (
	"encoding/json"
	"fmt"
	"net/http"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

// listChannelMembers serves GET /api/v1/channels/{id}/members — the user ids
// of every current member. Used by the task creation dialog when the user
// chooses "Assign to a channel": the client expands the channel into the
// underlying assigneeIds list and submits a normal multi-assignee task.
func (s *Server) listChannelMembers(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	ids, err := s.store.ChannelMemberIDs(r.Context(), claims.OrgID, channelID, claims.UserID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, ids)
}

// leaveChannel serves POST /api/v1/channels/{id}/leave. Idempotent — leaving
// a channel the caller already left returns 204 (no audit row written).
func (s *Server) leaveChannel(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	if err := s.store.LeaveChannel(r.Context(), claims.OrgID, channelID, claims.UserID); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// clearChannel hides every message in the channel for this caller only.
func (s *Server) clearChannel(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	if err := s.store.ClearChannel(r.Context(), claims.OrgID, channelID, claims.UserID); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) listChannels(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	chans, err := s.store.ListChannels(r.Context(), claims.OrgID, claims.UserID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, chans)
}

// listChannelMessages serves GET /api/v1/channels/{id}/messages?beforeSeq=&limit=.
//
// Same keyset contract as the conversation endpoint. This one mattered more:
// a conversation's history was re-read by two people, a channel's by every
// member on every open.
func (s *Server) listChannelMessages(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	beforeSeq, limit := pageParams(r, DefaultMessagePageSize, MaxMessagePageSize)
	msgs, err := s.store.ChannelMessages(r.Context(), claims.OrgID, channelID, claims.UserID, beforeSeq, limit)
	if err != nil {
		// mapErrR, not mapErr: see reply()'s own comment on the same swap —
		// carries r so a 403 here logs its route/request_id too. No other
		// effect; the response is identical either way.
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, msgs)
}

type sendChannelMsgReq struct {
	Body        string `json:"body"`
	ClientMsgID string `json:"clientMsgId"`
	// Optional system kind (e.g. "screenshot_attempt"); absent means an
	// ordinary message. Whitelisted below, same as sendMessage's Kind.
	Kind string `json:"kind"`
	// Message being quoted, if any. Mirrors sendReq/replyReq's ReplyToID.
	ReplyToID string `json:"replyToId"`
	// Required when Kind is "attachment_opened"/"attachment_downloaded".
	// Mirrors sendReq's AttachmentID — see its doc comment.
	AttachmentID string `json:"attachmentId"`
}

func (s *Server) sendChannelMessage(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	var req sendChannelMsgReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if req.Body == "" || !validUUID(req.ClientMsgID) {
		writeErr(w, http.StatusBadRequest, "body, clientMsgId required")
		return
	}
	if !validMessageBody(req.Body) {
		writeErr(w, http.StatusBadRequest, errBodyTooLong)
		return
	}
	if req.Kind != "" && !store.ValidMessageKind(req.Kind) {
		writeErr(w, http.StatusBadRequest, "unknown message kind")
		return
	}
	if req.ReplyToID != "" && !validUUID(req.ReplyToID) {
		writeErr(w, http.StatusBadRequest, "invalid replyToId")
		return
	}
	isAttachmentActivity := req.Kind == store.MessageKindAttachmentOpened || req.Kind == store.MessageKindAttachmentDownloaded
	if isAttachmentActivity && !validUUID(req.AttachmentID) {
		writeErr(w, http.StatusBadRequest, "attachmentId required")
		return
	}
	res, err := s.store.SendChannelMessage(r.Context(), claims.OrgID, channelID, claims.UserID, req.Body, req.ClientMsgID, req.Kind, req.ReplyToID, req.AttachmentID)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, res)
}

type addMembersReq struct {
	MemberIDs []string `json:"memberIds"`
}

func (s *Server) addChannelMembers(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	channelID := chi.URLParam(r, "id")
	if !validUUID(channelID) {
		writeErr(w, http.StatusBadRequest, "invalid channel id")
		return
	}
	var req addMembersReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if len(req.MemberIDs) > maxAddChannelMembersPerRequest {
		writeErr(w, http.StatusBadRequest, fmt.Sprintf("memberIds: at most %d per request", maxAddChannelMembersPerRequest))
		return
	}
	for _, id := range req.MemberIDs {
		if !validUUID(id) {
			writeErr(w, http.StatusBadRequest, "memberIds must be uuids")
			return
		}
	}
	if err := s.store.AddChannelMembers(r.Context(), claims.OrgID, channelID, claims.UserID, claims.Roles, req.MemberIDs); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

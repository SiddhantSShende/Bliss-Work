package api

import (
	"encoding/json"
	"net/http"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

type sendReq struct {
	RecipientID string `json:"recipientId"`
	Body        string `json:"body"`
	ClientMsgID string `json:"clientMsgId"`
	// Optional system kind (e.g. "call_missed"); absent means an ordinary
	// message. Whitelisted below — clients cannot invent kinds.
	Kind string `json:"kind"`
	// Which surface is sending: "chat" (default) or "mail". Only the Compose
	// dialog sends "mail", and only mail threads reach the Inbox.
	Origin string `json:"origin"`
	// Message being quoted, if any.
	ReplyToID string `json:"replyToId"`
	// Required when Kind is "attachment_opened"/"attachment_downloaded" — the
	// attachment the activity is about. The store re-resolves its real
	// filename and re-checks the caller may read it; Body is ignored for
	// these kinds (see store.attachmentForActivity).
	AttachmentID string `json:"attachmentId"`
}

func (s *Server) sendMessage(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req sendReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.RecipientID) || req.Body == "" || !validUUID(req.ClientMsgID) {
		writeErr(w, http.StatusBadRequest, "recipientId, body, clientMsgId required")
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
	// Whitelisted, like Kind: the origin decides whether this thread appears in
	// the Inbox, so a client must not be able to invent a third value.
	if req.Origin != "" && !store.ValidThreadOrigin(req.Origin) {
		writeErr(w, http.StatusBadRequest, "unknown origin")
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
	res, err := s.store.SendMessage(r.Context(), claims.OrgID, claims.UserID, req.RecipientID, req.Body, req.ClientMsgID,
		store.SendOptions{Kind: req.Kind, Origin: req.Origin, ReplyToID: req.ReplyToID, AttachmentID: req.AttachmentID})
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, res)
}

type replyReq struct {
	Body        string `json:"body"`
	ClientMsgID string `json:"clientMsgId"`
	// Message being quoted, if any. A reply always inherits its thread's origin,
	// so there is nothing to declare here.
	ReplyToID string `json:"replyToId"`
	// Optional system kind (e.g. "attachment_opened"); absent means an
	// ordinary reply. Whitelisted below, same as sendReq's Kind.
	Kind string `json:"kind"`
	// Required when Kind is "attachment_opened"/"attachment_downloaded" — see
	// sendReq's AttachmentID doc comment; Body is still required but ignored,
	// same as there, so every existing client keeps sending one.
	AttachmentID string `json:"attachmentId"`
}

func (s *Server) reply(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convID := chi.URLParam(r, "id")
	if !validUUID(convID) {
		writeErr(w, http.StatusBadRequest, "invalid conversation id")
		return
	}
	var req replyReq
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
	var res *store.SendResult
	var err error
	if isAttachmentActivity {
		// See store.ReplyAttachmentActivity: appends to the conversation's
		// existing thread instead of Reply's plain path, which would be fine
		// for an ordinary message but mints a fresh thread every call here.
		res, err = s.store.ReplyAttachmentActivity(r.Context(), claims.OrgID, claims.UserID, convID, req.Kind, req.AttachmentID, req.ClientMsgID)
	} else {
		res, err = s.store.Reply(r.Context(), claims.OrgID, claims.UserID, convID, req.Body, req.ClientMsgID, req.ReplyToID)
	}
	if err != nil {
		// mapErrR, not mapErr: carries r so the TEMPORARY authdiag log below
		// (triggered on a 403) can report the method/path/request_id of THIS
		// request. Same response body either way — see mapErrR's header
		// fallback — so this is a no-op for every caller except that log line.
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusCreated, res)
}

func (s *Server) ignore(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convID := chi.URLParam(r, "id")
	if !validUUID(convID) {
		writeErr(w, http.StatusBadRequest, "invalid conversation id")
		return
	}
	if err := s.store.Ignore(r.Context(), claims.OrgID, claims.UserID, convID); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// listMessages serves GET /api/v1/conversations/{id}/messages?beforeSeq=&limit=.
//
// Returns one page ascending by seq. Omitting beforeSeq gives the newest page;
// pass the lowest seq you hold to walk backwards through history. A short page
// (fewer rows than limit) means you have reached the beginning.
func (s *Server) listMessages(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convID := chi.URLParam(r, "id")
	if !validUUID(convID) {
		writeErr(w, http.StatusBadRequest, "invalid conversation id")
		return
	}
	beforeSeq, limit := pageParams(r, DefaultMessagePageSize, MaxMessagePageSize)
	msgs, err := s.store.ListMessages(r.Context(), claims.OrgID, claims.UserID, convID, beforeSeq, limit)
	if err != nil {
		s.mapErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, msgs)
}

type readReq struct {
	UpToSeq int64 `json:"upToSeq"`
}

func (s *Server) markRead(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	convID := chi.URLParam(r, "id")
	if !validUUID(convID) {
		writeErr(w, http.StatusBadRequest, "invalid conversation id")
		return
	}
	var req readReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if req.UpToSeq < 0 {
		writeErr(w, http.StatusBadRequest, "upToSeq must be >= 0")
		return
	}
	if err := s.store.MarkRead(r.Context(), claims.OrgID, claims.UserID, convID, req.UpToSeq); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) block(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	peerID := chi.URLParam(r, "id")
	if !validUUID(peerID) {
		writeErr(w, http.StatusBadRequest, "invalid user id")
		return
	}
	if err := s.store.Block(r.Context(), claims.OrgID, claims.UserID, peerID); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) unblock(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	peerID := chi.URLParam(r, "id")
	if !validUUID(peerID) {
		writeErr(w, http.StatusBadRequest, "invalid user id")
		return
	}
	if err := s.store.Unblock(r.Context(), claims.OrgID, claims.UserID, peerID); err != nil {
		s.mapErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

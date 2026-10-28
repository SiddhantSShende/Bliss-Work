package api

import (
	"encoding/json"
	"net/http"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/store"
)

// sendMailReq is the composed mail. Addresses arrive as typed; the store
// normalizes and validates each one and reports which address was rejected.
type sendMailReq struct {
	To       []string `json:"to"`
	Cc       []string `json:"cc"`
	Bcc      []string `json:"bcc"`
	Subject  string   `json:"subject"`
	BodyText string   `json:"bodyText"`
}

// sendMail serves POST /api/v1/mail/drafts/{id}/send.
//
// Sits behind the idempotency middleware: Send is the one action here with no
// natural client-supplied id, and a double-tap on a slow connection must not
// fan a mail out twice.
func (s *Server) sendMail(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	mailID := chi.URLParam(r, "id")
	if !validUUID(mailID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid mail id")
		return
	}
	var req sendMailReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	res, err := s.store.SendMail(r.Context(), store.SendMailInput{
		OrgID:    claims.OrgID,
		UserID:   claims.UserID,
		MailID:   mailID,
		To:       req.To,
		Cc:       req.Cc,
		Bcc:      req.Bcc,
		Subject:  req.Subject,
		BodyText: req.BodyText,
	})
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusCreated, res)
}

// getMail serves GET /api/v1/mail/{id} — the full email behind an Inbox row.
func (s *Server) getMail(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	mailID := chi.URLParam(r, "id")
	if !validUUID(mailID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid mail id")
		return
	}
	m, err := s.store.GetMail(r.Context(), claims.OrgID, claims.UserID, mailID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, m)
}

// markMailRead serves POST /api/v1/mail/{id}/read.
func (s *Server) markMailRead(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	mailID := chi.URLParam(r, "id")
	if !validUUID(mailID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid mail id")
		return
	}
	if err := s.store.MarkMailRead(r.Context(), claims.OrgID, claims.UserID, mailID); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

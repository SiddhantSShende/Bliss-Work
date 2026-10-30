package api

import (
	"encoding/json"
	"errors"
	"net/http"
	"time"

	"github.com/go-chi/chi/v5"

	mw "github.com/task-board/messaging-svc/internal/middleware"
	"github.com/task-board/messaging-svc/internal/store"
)

// inboundMailReq is what the MTA-side ingestion posts. See
// store.InboundMailInput for why this contract is parsed rather than raw MIME.
type inboundMailReq struct {
	OrgID             string   `json:"orgId"`
	ExternalMessageID string   `json:"externalMessageId"`
	FromAddress       string   `json:"fromAddress"`
	FromName          string   `json:"fromName"`
	Subject           string   `json:"subject"`
	BodyText          string   `json:"bodyText"`
	BodyHTML          string   `json:"bodyHtml"`
	To                []string `json:"to"`
	Cc                []string `json:"cc"`
	SentAt            string   `json:"sentAt"`
}

// receiveInboundMail serves POST /internal/mail/inbound.
//
// Auth: the shared X-Internal-Token, same as the delivery-ack endpoint. NOT
// under /api/v1, so no JWT middleware and no CORS — this is reachable only from
// inside the deployment network by whatever terminates SMTP.
//
// A duplicate Message-ID answers 200 rather than an error: webhooks retry on
// anything that is not a success, and the correct outcome of a retry is "yes,
// I already have that one" — answering 409 would make the sender keep trying.
func (s *Server) receiveInboundMail(w http.ResponseWriter, r *http.Request) {
	if !internalAuthOK(r) {
		writeErrR(w, r, http.StatusUnauthorized, "bad internal token")
		return
	}
	var req inboundMailReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.OrgID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid orgId")
		return
	}
	var sentAt time.Time
	if req.SentAt != "" {
		parsed, err := time.Parse(time.RFC3339, req.SentAt)
		if err != nil {
			writeErrR(w, r, http.StatusBadRequest, "sentAt must be RFC3339")
			return
		}
		sentAt = parsed.UTC()
	}
	mailID, delivered, err := s.store.DeliverInboundMail(r.Context(), store.InboundMailInput{
		OrgID:             req.OrgID,
		ExternalMessageID: req.ExternalMessageID,
		FromAddress:       req.FromAddress,
		FromName:          req.FromName,
		Subject:           req.Subject,
		BodyText:          req.BodyText,
		BodyHTML:          req.BodyHTML,
		To:                req.To,
		Cc:                req.Cc,
		SentAt:            sentAt,
	})
	if errors.Is(err, store.ErrMailDuplicate) {
		// mailID still carries the EXISTING mail's id (see
		// existingMailIDByExternalRef) — a caller syncing a second connected
		// mailbox's copy of an already-known mail needs it to link its own
		// connection, even though nothing new was stored.
		writeJSON(w, http.StatusOK, map[string]any{"duplicate": true, "mailId": mailID})
		return
	}
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"mailId": mailID, "delivered": delivered})
}

type setMailExternalRefReq struct {
	OrgID             string `json:"orgId"`
	ExternalMessageID string `json:"externalMessageId"`
}

// internalSetMailExternalRef serves PATCH /internal/mail/{mailId}/external-ref.
//
// See store.SetMailExternalRef for why this exists and why it's safe to call
// more than once. Always 204 on a syntactically valid request — whether the
// row existed, already had a value, or belonged to a different org than
// claimed (RLS-bypass UPDATE simply matches 0 rows) all look identical to the
// caller on purpose: this is bookkeeping for a future dedup, not something
// integrations-svc's send path should ever treat as a reason to fail an
// already-completed send.
func (s *Server) internalSetMailExternalRef(w http.ResponseWriter, r *http.Request) {
	if !internalAuthOK(r) {
		writeErrR(w, r, http.StatusUnauthorized, "bad internal token")
		return
	}
	mailID := chi.URLParam(r, "mailId")
	if !validUUID(mailID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid mailId")
		return
	}
	var req setMailExternalRefReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.OrgID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid orgId")
		return
	}
	if err := s.store.SetMailExternalRef(r.Context(), req.OrgID, mailID, req.ExternalMessageID); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type markMailReadForOwnerReq struct {
	OrgID       string `json:"orgId"`
	OwnerUserID string `json:"ownerUserId"`
	IsRead      bool   `json:"isRead"`
}

// internalMarkMailReadForOwner serves POST /internal/mail/{mailId}/read-for-owner.
//
// The INBOUND half of read-state sync — see store.SetMailReadForOwner for why
// this is a separate function from the user-facing MarkMailRead. A 404 (no
// inbox row for this exact owner+mail) is reported as success: there is
// nothing to mark, which is the expected outcome for a mail that hasn't
// reached this owner's BlissWork mailbox yet.
func (s *Server) internalMarkMailReadForOwner(w http.ResponseWriter, r *http.Request) {
	if !internalAuthOK(r) {
		writeErrR(w, r, http.StatusUnauthorized, "bad internal token")
		return
	}
	mailID := chi.URLParam(r, "mailId")
	if !validUUID(mailID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid mailId")
		return
	}
	var req markMailReadForOwnerReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.OrgID) || !validUUID(req.OwnerUserID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid orgId/ownerUserId")
		return
	}
	err := s.store.SetMailReadForOwner(r.Context(), req.OrgID, req.OwnerUserID, mailID, req.IsRead)
	if errors.Is(err, store.ErrNotFound) {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type hideMailForOwnerReq struct {
	OrgID       string `json:"orgId"`
	OwnerUserID string `json:"ownerUserId"`
}

// internalHideMailForOwner serves POST /internal/mail/{mailId}/hide-for-owner.
//
// See store.HideMailForOwner for why this is a separate function from the
// user-facing SetInboxItemHidden rather than a thin wrapper over it. A 404
// (no inbox row for this exact owner+mail) is reported as success — there was
// nothing to hide, which is the expected outcome for, e.g., a webhook
// redelivery of the same Outlook deletion.
func (s *Server) internalHideMailForOwner(w http.ResponseWriter, r *http.Request) {
	if !internalAuthOK(r) {
		writeErrR(w, r, http.StatusUnauthorized, "bad internal token")
		return
	}
	mailID := chi.URLParam(r, "mailId")
	if !validUUID(mailID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid mailId")
		return
	}
	var req hideMailForOwnerReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if !validUUID(req.OrgID) || !validUUID(req.OwnerUserID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid orgId/ownerUserId")
		return
	}
	err := s.store.HideMailForOwner(r.Context(), req.OrgID, req.OwnerUserID, mailID)
	if errors.Is(err, store.ErrNotFound) {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// internalMailAttachment serves GET /internal/mail/{mailId}/attachments/{id}.
//
// This is where the SMTP relay gets the bytes of a file someone attached. The
// bytes live on a volume mounted into THIS service only, so email-worker asks
// for them rather than reading another service's disk — the same boundary that
// makes it ask auth-svc for a member's address instead of reading authdb.
//
// Auth: the shared X-Internal-Token, as with the two endpoints above, plus
// GetSentMailAttachment's own check that the file really is on that mail and
// that the mail has been sent. Reachable only from inside the deployment
// network; it must not be published through Caddy.
//
// Always Content-Disposition: attachment and nosniff. Nothing here is ever
// rendered — the one caller is a program building a MIME part — and serving a
// user-supplied file inline on this origin is the XSS foot-gun downloadMedia
// documents at length. Same reason the declared MIME is echoed rather than
// trusted for display.
func (s *Server) internalMailAttachment(w http.ResponseWriter, r *http.Request) {
	clearBodyDeadlines(w)
	if !internalAuthOK(r) {
		writeErrR(w, r, http.StatusUnauthorized, "bad internal token")
		return
	}
	orgID := r.URL.Query().Get("orgId")
	if !validUUID(orgID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid orgId")
		return
	}
	att, err := s.store.GetSentMailAttachment(
		r.Context(), orgID, chi.URLParam(r, "mailId"), chi.URLParam(r, "id"))
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	f, err := s.blobs.Open(orgID, att.SHA256)
	if err != nil {
		// The row outlived its bytes. Logged rather than retried: the relay
		// treats this as "cannot attach" and still sends the mail, which is the
		// right outcome — the message matters more than the file.
		s.log.Error("mail attachment blob missing", "mail_id", chi.URLParam(r, "mailId"),
			"attachment_id", chi.URLParam(r, "id"), "sha256", att.SHA256,
			"request_id", mw.RequestIDFromContext(r.Context()))
		writeErrR(w, r, http.StatusNotFound, "file not found")
		return
	}
	defer f.Close()

	h := w.Header()
	h.Set("Content-Type", "application/octet-stream")
	h.Set("Content-Disposition", "attachment")
	h.Set("X-Content-Type-Options", "nosniff")
	http.ServeContent(w, r, "", f.ModTime(), f)
}

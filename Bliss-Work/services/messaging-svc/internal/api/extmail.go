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
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/extmail/oauth"
	"github.com/task-board/messaging-svc/internal/extmail/service"
	"github.com/task-board/messaging-svc/internal/extmail/smtpc"
	"github.com/task-board/messaging-svc/internal/media"
	"github.com/task-board/messaging-svc/internal/store"
)

// External mailboxes — Gmail, Outlook and generic IMAP/SMTP — folded into the
// existing mail experience. The service in internal/extmail/service holds the
// logic; this file is the HTTP translation of it.
//
// Registered only when EXTMAIL_ENABLED: with the flag off none of these routes
// exist, so the service is byte-for-byte the old one from a client's point of view.

// WithExtMail enables external mail.
func (s *Server) WithExtMail(svc *service.Service, cfg config.ExtMailConfig) *Server {
	s.ext, s.extCfg = svc, cfg
	return s
}

// extErr maps a service error to a status and a stable machine code the client
// can switch on. Messages are the service's user-facing text; nothing from a
// remote server is ever included.
func (s *Server) extErr(w http.ResponseWriter, r *http.Request, err error) {
	var refused *service.ErrAttachmentRefused
	switch {
	case errors.As(err, &refused):
		status := http.StatusUnprocessableEntity
		if refused.Verdict == "scan_unavailable" {
			status = http.StatusServiceUnavailable
		}
		writeAPIError(w, r, status, ErrorCode("attachment_"+refused.Verdict), refused.Error())
	case errors.Is(err, service.ErrNotEntitled):
		writeAPIError(w, r, http.StatusForbidden, "plan_required", err.Error())
	case errors.Is(err, service.ErrNotConfigured):
		writeAPIError(w, r, http.StatusServiceUnavailable, "not_configured", err.Error())
	case errors.Is(err, service.ErrBadRequest):
		writeAPIError(w, r, http.StatusBadRequest, CodeBadRequest, err.Error())
	case errors.Is(err, service.ErrAuthFailed):
		writeAPIError(w, r, http.StatusUnprocessableEntity, "auth_failed", err.Error())
	case errors.Is(err, service.ErrInsecure):
		writeAPIError(w, r, http.StatusUnprocessableEntity, "tls_failed", err.Error())
	case errors.Is(err, service.ErrBlockedHost):
		writeAPIError(w, r, http.StatusUnprocessableEntity, "blocked_host", err.Error())
	case errors.Is(err, service.ErrUnreachable):
		writeAPIError(w, r, http.StatusBadGateway, "unreachable", err.Error())
	case errors.Is(err, service.ErrNeedsReauth):
		writeAPIError(w, r, http.StatusConflict, "needs_reauth", err.Error())
	case errors.Is(err, service.ErrStale):
		writeAPIError(w, r, http.StatusConflict, "stale", err.Error())
	case errors.Is(err, store.ErrStagedQuota):
		writeAPIError(w, r, http.StatusRequestEntityTooLarge, "attachment_quota", err.Error())
	case errors.Is(err, store.ErrStagedGone):
		writeAPIError(w, r, http.StatusConflict, "attachment_gone", err.Error())
	case errors.Is(err, store.ErrStagedTooMany):
		writeAPIError(w, r, http.StatusBadRequest, CodeBadRequest, err.Error())
	case errors.Is(err, service.ErrSendLimit):
		w.Header().Set("Retry-After", "600")
		writeAPIError(w, r, http.StatusTooManyRequests, CodeRateLimited, err.Error())
	case errors.Is(err, service.ErrBusy):
		w.Header().Set("Retry-After", "3")
		writeAPIError(w, r, http.StatusServiceUnavailable, "busy", err.Error())
	case errors.Is(err, service.ErrUnsupported):
		writeAPIError(w, r, http.StatusConflict, "unsupported", err.Error())
	case errors.Is(err, store.ErrExtAccountExists):
		writeAPIError(w, r, http.StatusConflict, "already_connected", err.Error())
	case errors.Is(err, store.ErrExtAccountLimit):
		writeAPIError(w, r, http.StatusConflict, "limit_reached", err.Error())
	default:
		s.mapErrR(w, r, err)
	}
}

func decodeJSON(r *http.Request, v any) bool {
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	return dec.Decode(v) == nil
}

// extConnectBudget is the per-minute allowance for operations that make this
// service dial a third-party server with a user-supplied credential. Tight on
// purpose: such an endpoint is otherwise a credential-guessing and port-probing
// tool aimed at mail providers, and a member needs to connect a mailbox once.
const extConnectBudget = 5

func (s *Server) allowConnect(w http.ResponseWriter, r *http.Request, userID string) bool {
	if s.limiter.Allow("extmail-connect:"+userID, extConnectBudget) {
		return true
	}
	w.Header().Set("Retry-After", "60")
	writeAPIError(w, r, http.StatusTooManyRequests, CodeRateLimited, "too many connection attempts; wait a minute")
	return false
}

// ── accounts ────────────────────────────────────────────────────────────────

// recordPlan remembers the plan claim of a member's token so the workers have SOMETHING
// to go on before auth-svc has answered for this org. It never overrides auth-svc
// (see store.UpsertExtOrgState) and is throttled to one write per org per minute.
func (s *Server) recordPlan(r *http.Request, c *auth.Claims) {
	if c.Plan == "" {
		return
	}
	now := time.Now()
	if v, ok := s.planSeen.Load(c.OrgID); ok && now.Sub(v.(time.Time)) < time.Minute {
		return
	}
	s.planSeen.Store(c.OrgID, now)
	// A failed hint is not fatal (auth-svc stays authoritative) but must be visible.
	if err := s.store.UpsertExtOrgState(r.Context(), store.ExtOrgState{OrgID: c.OrgID, Plan: c.Plan, Source: "jwt"}); err != nil {
		s.log.Warn("extmail: record jwt plan hint failed", "org", c.OrgID, "err", err)
	}
}

func (s *Server) listExtAccounts(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	s.recordPlan(r, c)
	plan := s.ext.EffectivePlan(r.Context(), c.OrgID, c.Plan)
	accts, err := s.ext.ListAccounts(r.Context(), c.OrgID, c.UserID)
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"accounts": accts,
		// What this plan may connect, so the UI offers only real choices.
		"entitlements": map[string]bool{
			oauth.Gmail:     s.ext.Entitled(oauth.Gmail, plan),
			oauth.Microsoft: s.ext.Entitled(oauth.Microsoft, plan),
			"imap":          s.ext.Entitled("imap", plan),
		},
		"available": map[string]bool{
			oauth.Gmail:     s.ext.OAuth != nil && s.ext.OAuth.Configured(oauth.Gmail),
			oauth.Microsoft: s.ext.OAuth != nil && s.ext.OAuth.Configured(oauth.Microsoft),
			"imap":          true,
		},
	})
}

type connectIMAPBody struct {
	Email        string `json:"email"`
	DisplayName  string `json:"displayName"`
	Username     string `json:"username"`
	Password     string `json:"password"`
	IMAPHost     string `json:"imapHost"`
	IMAPPort     int    `json:"imapPort"`
	IMAPSecurity string `json:"imapSecurity"`
	SMTPHost     string `json:"smtpHost"`
	SMTPPort     int    `json:"smtpPort"`
	SMTPSecurity string `json:"smtpSecurity"`
}

func (s *Server) connectExtIMAP(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	if !s.allowConnect(w, r, c.UserID) {
		return
	}
	var b connectIMAPBody
	if !decodeJSON(r, &b) {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	a, err := s.ext.ConnectIMAP(r.Context(), c.OrgID, c.UserID, s.ext.EffectivePlan(r.Context(), c.OrgID, c.Plan), service.ConnectIMAPRequest{
		Email: b.Email, DisplayName: b.DisplayName, Username: b.Username, Password: b.Password,
		IMAPHost: b.IMAPHost, IMAPPort: b.IMAPPort, IMAPSecurity: b.IMAPSecurity,
		SMTPHost: b.SMTPHost, SMTPPort: b.SMTPPort, SMTPSecurity: b.SMTPSecurity})
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	writeJSON(w, http.StatusCreated, a)
}

func (s *Server) patchExtAccount(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) {
		writeErrR(w, r, http.StatusBadRequest, "invalid account id")
		return
	}
	var b struct {
		RetentionDays *int  `json:"retentionDays"`
		SyncEnabled   *bool `json:"syncEnabled"`
	}
	if !decodeJSON(r, &b) || (b.RetentionDays == nil && b.SyncEnabled == nil) {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	maxRet := 3650
	if m := s.extCfg.MaxRetentionDays; m > 0 && m < maxRet {
		maxRet = m // the org-level retention policy
	}
	if b.RetentionDays != nil && (*b.RetentionDays < 1 || *b.RetentionDays > maxRet) {
		writeErrR(w, r, http.StatusBadRequest, fmt.Sprintf("retentionDays must be between 1 and %d", maxRet))
		return
	}
	if err := s.store.UpdateExtAccountSettings(r.Context(), c.OrgID, c.UserID, id, b.RetentionDays, b.SyncEnabled); err != nil {
		s.extErr(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) deleteExtAccount(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) {
		writeErrR(w, r, http.StatusBadRequest, "invalid account id")
		return
	}
	if err := s.ext.Disconnect(r.Context(), c.OrgID, c.UserID, id); err != nil {
		s.extErr(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) reconnectExtAccount(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) || !s.allowConnect(w, r, c.UserID) {
		return
	}
	var b struct {
		Password string `json:"password"`
	}
	if !decodeJSON(r, &b) {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if err := s.ext.ReconnectPassword(r.Context(), c.OrgID, c.UserID, id, b.Password); err != nil {
		s.extErr(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// ── OAuth ───────────────────────────────────────────────────────────────────

func (s *Server) startExtOAuth(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	if !s.allowConnect(w, r, c.UserID) {
		return
	}
	var b struct {
		AccountID     string `json:"accountId"`
		RedirectAfter string `json:"redirectAfter"`
	}
	if r.ContentLength != 0 && !decodeJSON(r, &b) {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if b.AccountID != "" && !validUUID(b.AccountID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid account id")
		return
	}
	u, session, err := s.ext.StartOAuth(r.Context(), c.OrgID, c.UserID, s.ext.EffectivePlan(r.Context(), c.OrgID, c.Plan), chi.URLParam(r, "provider"), b.AccountID, b.RedirectAfter)
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	// Binds this authorisation to THIS browser: the callback must present the
	// cookie, so a state value leaked from a URL cannot complete the flow elsewhere.
	http.SetCookie(w, &http.Cookie{
		Name: service.OAuthSessionCookie, Value: session, Path: "/", MaxAge: 600,
		HttpOnly: true, Secure: s.extCfg.OAuthRedirectBase == "" || len(s.extCfg.OAuthRedirectBase) > 7 && s.extCfg.OAuthRedirectBase[:8] == "https://",
		SameSite: http.SameSiteLaxMode,
	})
	writeJSON(w, http.StatusOK, map[string]string{"url": u})
}

// extOAuthCallback serves GET /ext-mail/oauth/callback/{provider}.
//
// PUBLIC (no JWT): it is a browser redirect from Google/Microsoft. Everything is
// established from the stored state row and the cookie set at Start — nothing in
// the query string is trusted beyond being the lookup key and the authorisation code.
func (s *Server) extOAuthCallback(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	var cookie string
	if ck, err := r.Cookie(service.OAuthSessionCookie); err == nil {
		cookie = ck.Value
	}
	provider := chi.URLParam(r, "provider")
	res := s.ext.FinishOAuth(r.Context(), provider, q.Get("state"), q.Get("code"), q.Get("error"), cookie)
	http.SetCookie(w, &http.Cookie{Name: service.OAuthSessionCookie, Value: "", Path: "/", MaxAge: -1, HttpOnly: true, SameSite: http.SameSiteLaxMode})

	dest := res.Redirect
	if dest == "" {
		dest = "/app/mail"
	}
	sep := "?"
	for _, c := range dest {
		if c == '?' {
			sep = "&"
		}
	}
	// outcome is one of our own fixed codes, never provider text.
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Referrer-Policy", "no-referrer")
	http.Redirect(w, r, s.extCfg.WebBase+dest+sep+"extmail="+res.Outcome, http.StatusFound)
}

// ── messages ────────────────────────────────────────────────────────────────

func parseExtCursor(raw string) (*store.ExtCursor, bool) {
	if raw == "" {
		return nil, true
	}
	var c store.ExtCursor
	b, err := decodeB64(raw)
	if err != nil || json.Unmarshal(b, &c) != nil || c.ID == "" || !validUUID(c.ID) {
		return nil, false
	}
	return &c, true
}

func extLimit(r *http.Request, def, max int) int {
	if v := r.URL.Query().Get("limit"); v != "" {
		if n, err := strconv.Atoi(v); err == nil && n > 0 && n <= max {
			return n
		}
	}
	return def
}

var extFolders = map[string]bool{"inbox": true, "sent": true, "drafts": true, "archive": true, "trash": true}

func (s *Server) listExtMessages(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	q := r.URL.Query()
	folder := q.Get("folder")
	if folder != "" && !extFolders[folder] {
		writeErrR(w, r, http.StatusBadRequest, "unknown folder")
		return
	}
	acct := q.Get("accountId")
	if acct != "" && !validUUID(acct) {
		writeErrR(w, r, http.StatusBadRequest, "invalid accountId")
		return
	}
	cur, ok := parseExtCursor(q.Get("cursor"))
	if !ok {
		writeErrR(w, r, http.StatusBadRequest, "invalid cursor")
		return
	}
	if len(q.Get("q")) > 200 {
		writeErrR(w, r, http.StatusBadRequest, "query too long")
		return
	}
	items, next, err := s.store.ListExtMessages(r.Context(), c.OrgID, c.UserID,
		store.ExtListFilter{Folder: folder, AccountID: acct, UnreadOnly: isTruthyParam(q, "unread"), Query: q.Get("q")}, cur, extLimit(r, 50, 100))
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	out := map[string]any{"items": items, "nextCursor": nil}
	if next != nil {
		out["nextCursor"] = encodeB64(jsonBytes(next))
	}
	writeJSON(w, http.StatusOK, out)
}

func (s *Server) getExtMessage(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) {
		writeErrR(w, r, http.StatusBadRequest, "invalid message id")
		return
	}
	m, err := s.store.GetExtMessage(r.Context(), c.OrgID, c.UserID, id)
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, m)
}

// extAction serves the four provider-side message actions.
func (s *Server) extAction(action string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		c, _ := auth.FromContext(r.Context())
		id := chi.URLParam(r, "id")
		if !validUUID(id) {
			writeErrR(w, r, http.StatusBadRequest, "invalid message id")
			return
		}
		var err error
		switch action {
		case "read", "star":
			var b struct {
				Value *bool `json:"value"`
			}
			if !decodeJSON(r, &b) || b.Value == nil {
				writeErrR(w, r, http.StatusBadRequest, "value (boolean) is required")
				return
			}
			if action == "read" {
				err = s.ext.SetRead(r.Context(), c.OrgID, c.UserID, id, *b.Value)
			} else {
				err = s.ext.SetStarred(r.Context(), c.OrgID, c.UserID, id, *b.Value)
			}
		case "archive":
			err = s.ext.Archive(r.Context(), c.OrgID, c.UserID, id)
		case "trash":
			err = s.ext.Trash(r.Context(), c.OrgID, c.UserID, id)
		}
		if err != nil {
			s.extErr(w, r, err)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}
}

// downloadExtAttachment streams one scanned attachment.
//
// Always an opaque download (Content-Disposition: attachment, octet-stream,
// nosniff) — the one exception is a sniffed raster image requested with
// ?inline=1, which exists so cid: images render in the message view.
func (s *Server) downloadExtAttachment(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	mid, aid := chi.URLParam(r, "id"), chi.URLParam(r, "attId")
	if !validUUID(mid) || !validUUID(aid) {
		writeErrR(w, r, http.StatusBadRequest, "invalid id")
		return
	}
	clearBodyDeadlines(w)
	d, err := s.ext.DownloadAttachment(r.Context(), c.OrgID, c.UserID, mid, aid, isTruthyParam(r.URL.Query(), "inline"))
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	h := w.Header()
	h.Set("Content-Type", d.ContentType)
	h.Set("Content-Disposition", media.ContentDisposition(d.Inline, d.Filename))
	h.Set("X-Content-Type-Options", "nosniff")
	h.Set("Content-Security-Policy", "default-src 'none'; sandbox")
	h.Set("Cache-Control", "private, no-store")
	h.Set("Content-Length", strconv.Itoa(len(d.Data)))
	_, _ = w.Write(d.Data)
}

// ── sending ─────────────────────────────────────────────────────────────────

type extAddr struct {
	Name    string `json:"name"`
	Address string `json:"address"`
}

func toAddrs(in []extAddr) []smtpc.Address {
	out := make([]smtpc.Address, 0, len(in))
	for _, a := range in {
		out = append(out, smtpc.Address{Name: a.Name, Address: a.Address})
	}
	return out
}

func (s *Server) sendExtMail(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	var b struct {
		AccountID        string    `json:"accountId"`
		To               []extAddr `json:"to"`
		Cc               []extAddr `json:"cc"`
		Bcc              []extAddr `json:"bcc"`
		Subject          string    `json:"subject"`
		BodyText         string    `json:"bodyText"`
		ReplyToMessageID string    `json:"replyToMessageId"`
		IdempotencyKey   string    `json:"idempotencyKey"`
		AttachmentIDs    []string  `json:"attachmentIds"`
	}
	if !decodeJSON(r, &b) || !validUUID(b.AccountID) || (b.ReplyToMessageID != "" && !validUUID(b.ReplyToMessageID)) || len(b.IdempotencyKey) > 100 {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if k := r.Header.Get("Idempotency-Key"); k != "" && b.IdempotencyKey == "" && len(k) <= 100 {
		b.IdempotencyKey = k
	}
	// Required: SMTP cannot guarantee exactly-once, so the one duplicate we CAN prevent —
	// a client retrying or double-submitting the same compose — is prevented by key.
	if b.IdempotencyKey == "" {
		writeAPIError(w, r, http.StatusBadRequest, "idempotency_key_required", "an Idempotency-Key is required to send")
		return
	}
	for _, a := range b.AttachmentIDs {
		if !validUUID(a) {
			writeErrR(w, r, http.StatusBadRequest, "invalid attachment id")
			return
		}
	}
	id, err := s.ext.QueueSend(r.Context(), c.OrgID, c.UserID, s.ext.EffectivePlan(r.Context(), c.OrgID, c.Plan), service.SendRequest{
		AccountID: b.AccountID, To: toAddrs(b.To), Cc: toAddrs(b.Cc), Bcc: toAddrs(b.Bcc), Subject: b.Subject,
		TextBody: b.BodyText, ReplyToMessageID: b.ReplyToMessageID, IdempotencyKey: b.IdempotencyKey, AttachmentIDs: b.AttachmentIDs})
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	writeJSON(w, http.StatusAccepted, map[string]string{"outgoingId": id, "status": "queued"})
}

// resolveExtOutgoing serves POST /mail/ext/outgoing/{id}/resend|discard — the member's
// decision on a send whose outcome is unknown.
func (s *Server) resolveExtOutgoing(action string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		c, _ := auth.FromContext(r.Context())
		id := chi.URLParam(r, "id")
		if !validUUID(id) {
			writeErrR(w, r, http.StatusBadRequest, "invalid id")
			return
		}
		if err := s.ext.ResolveSend(r.Context(), c.OrgID, c.UserID, id, action); err != nil {
			if errors.Is(err, store.ErrExtNotAmbiguous) {
				writeAPIError(w, r, http.StatusConflict, "not_ambiguous", err.Error())
				return
			}
			s.extErr(w, r, err)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}
}

func (s *Server) getExtOutgoing(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) {
		writeErrR(w, r, http.StatusBadRequest, "invalid id")
		return
	}
	st, err := s.store.GetExtOutgoingStatus(r.Context(), c.OrgID, c.UserID, id)
	if err != nil {
		s.extErr(w, r, err)
		return
	}
	writeJSON(w, http.StatusOK, st)
}

func jsonBytes(v any) []byte { b, _ := json.Marshal(v); return b }

func encodeB64(b []byte) string          { return base64.RawURLEncoding.EncodeToString(b) }
func decodeB64(s string) ([]byte, error) { return base64.RawURLEncoding.DecodeString(s) }

// uploadExtAttachment serves POST /api/v1/mail/ext/attachments (multipart/form-data:
// accountId, then file). The ONE large-body route of external mail: like the chat
// upload it sits outside the 1 MiB group and caps itself, and it STREAMS the parts —
// the file is read up to its limit and no further, so an oversized or endless body is
// cut off rather than buffered.
func (s *Server) uploadExtAttachment(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	if !s.limiter.Allow("extmail-upload:"+c.UserID, 20) {
		w.Header().Set("Retry-After", "60")
		writeAPIError(w, r, http.StatusTooManyRequests, CodeRateLimited, "too many uploads; wait a minute")
		return
	}
	max := s.extCfg.SendAttachmentsMax
	if max <= 0 {
		max = 18 << 20
	}
	clearBodyDeadlines(w)
	// File + framing + the small accountId field.
	r.Body = http.MaxBytesReader(w, r.Body, max+(1<<20))
	mr, err := r.MultipartReader()
	if err != nil {
		writeErrR(w, r, http.StatusBadRequest, "expected multipart/form-data")
		return
	}
	var accountID string
	for {
		part, err := mr.NextPart()
		if err != nil {
			writeErrR(w, r, http.StatusBadRequest, "an accountId field and a file are required")
			return
		}
		switch part.FormName() {
		case "accountId":
			b, _ := io.ReadAll(io.LimitReader(part, 64))
			accountID = strings.TrimSpace(string(b))
			if !validUUID(accountID) {
				writeErrR(w, r, http.StatusBadRequest, "invalid accountId")
				return
			}
		case "file":
			if accountID == "" {
				writeErrR(w, r, http.StatusBadRequest, "accountId must come before the file")
				return
			}
			data, err := io.ReadAll(io.LimitReader(part, max+1))
			if err != nil {
				writeAPIError(w, r, http.StatusRequestEntityTooLarge, "attachment_too_large", "the file is too large")
				return
			}
			if int64(len(data)) > max {
				writeAPIError(w, r, http.StatusUnprocessableEntity, "attachment_too_large", "the file is too large")
				return
			}
			st, err := s.ext.StageAttachment(r.Context(), c.OrgID, c.UserID, s.ext.EffectivePlan(r.Context(), c.OrgID, c.Plan), accountID, part.FileName(), part.Header.Get("Content-Type"), data)
			if err != nil {
				s.extErr(w, r, err)
				return
			}
			writeJSON(w, http.StatusCreated, st)
			return
		default:
			_, _ = io.Copy(io.Discard, io.LimitReader(part, 1<<10))
		}
	}
}

func (s *Server) deleteExtStaged(w http.ResponseWriter, r *http.Request) {
	c, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) {
		writeErrR(w, r, http.StatusBadRequest, "invalid id")
		return
	}
	if err := s.ext.DeleteStaged(r.Context(), c.OrgID, c.UserID, id); err != nil {
		s.extErr(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

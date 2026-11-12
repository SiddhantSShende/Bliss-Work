package api

import (
	"encoding/json"
	"errors"
	"net/http"
	"time"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/media"
	mw "github.com/task-board/messaging-svc/internal/middleware"
	"github.com/task-board/messaging-svc/internal/store"
)

// commitAttachment makes an uploaded blob permanent. The client calls it once
// the message referencing the attachment has been accepted; until then the row
// expires on its own, because the reference lives inside an encrypted body that
// the server can never read to discover orphans.
func (s *Server) commitAttachment(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	id := chi.URLParam(r, "id")
	if !validUUID(id) {
		writeErrR(w, r, http.StatusBadRequest, "invalid attachment id")
		return
	}
	if err := s.store.CommitAttachment(r.Context(), claims.OrgID, claims.UserID, id); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type linksReq struct {
	IDs []string `json:"ids"`
}

type linkDTO struct {
	ID        string `json:"id"`
	URL       string `json:"url"`
	ExpiresAt string `json:"expiresAt"`
}

// attachmentLinks mints short-lived signed download URLs in a batch.
//
// A browser cannot put an Authorization header on <img src> / <video src>, so
// the URL itself has to carry the authorization. The token binds attachment,
// org, user and expiry; the download handler still re-checks membership, so a
// leaked link does not outlive the sharer's own access.
func (s *Server) attachmentLinks(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req linksReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErrR(w, r, http.StatusBadRequest, "invalid body")
		return
	}
	if len(req.IDs) == 0 {
		writeJSON(w, http.StatusOK, []linkDTO{})
		return
	}

	allowed, err := s.store.AuthorizeAttachmentReads(r.Context(), claims.OrgID, claims.UserID, req.IDs)
	if err != nil {
		if errors.Is(err, store.ErrForbidden) {
			s.mapErrR(w, r, err)
			return
		}
		// Batch-shape complaints (too many ids, malformed uuid) are client errors.
		writeErrR(w, r, http.StatusBadRequest, err.Error())
		return
	}

	exp := time.Now().Add(s.mediaCfg.URLTTL)
	out := make([]linkDTO, 0, len(allowed))
	for _, id := range allowed {
		tok := s.signer.Sign(media.Grant{
			AttachmentID: id,
			OrgID:        claims.OrgID,
			UserID:       claims.UserID,
			Exp:          exp,
		})
		out = append(out, linkDTO{
			ID:        id,
			URL:       "/media/" + id + "?t=" + tok,
			ExpiresAt: exp.UTC().Format(time.RFC3339),
		})
	}
	writeJSON(w, http.StatusOK, out)
}

// downloadMedia serves attachment bytes.
//
// This route sits OUTSIDE /api/v1 and therefore outside the JWT middleware,
// because the browser physically cannot authenticate a subresource GET. The
// signed token authenticates; GetAttachmentForDownload then AUTHORIZES by
// re-checking scope membership as the granted user on every single hit — so
// leaving a channel revokes access immediately rather than at token expiry.
func (s *Server) downloadMedia(w http.ResponseWriter, r *http.Request) {
	clearBodyDeadlines(w)
	grant, err := s.signer.Verify(r.URL.Query().Get("t"))
	if err != nil {
		// Deliberately uniform: distinguishing expired from forged from
		// malformed is free information for someone probing the format.
		writeAPIError(w, r, http.StatusForbidden, CodeForbidden, "invalid or expired link")
		return
	}
	id := chi.URLParam(r, "id")
	// The kind check is what keeps this route to attachments: a recording link
	// carries the same signature over a different resource, and neither should
	// open the other's door.
	if id != grant.AttachmentID || grant.Kind != media.KindAttachment {
		writeAPIError(w, r, http.StatusForbidden, CodeForbidden, "invalid or expired link")
		return
	}

	if s.denyIfOrgSuspended(w, r, grant.OrgID) {
		return
	}
	att, err := s.store.GetAttachmentForDownload(r.Context(), grant.OrgID, grant.UserID, id)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}

	f, err := s.blobs.Open(att.OrgID, att.SHA256)
	if err != nil {
		s.log.Error("media blob missing", "attachment_id", id, "sha256", att.SHA256,
			"request_id", mw.RequestIDFromContext(r.Context()))
		writeAPIError(w, r, http.StatusNotFound, CodeNotFound, "file not found")
		return
	}
	defer f.Close()

	// ServeAs (via ServeHeaders) is the XSS boundary: only a closed allowlist of
	// inert types is ever served inline, everything else is downgraded to
	// octet-stream AND forced to attachment. See internal/media/mime.go.
	//
	// `?dl=1` is the EXPLICIT Download (a file's 3-dot menu → Download): it forces
	// `attachment` even for a type that would render inline. A normal open never
	// sends it. It is deliberately not part of the signed grant — whoever holds a
	// valid link could already read these bytes, and the flag can only make the
	// browser treat them more strictly, never less.
	ct, disposition := media.ServeHeaders(att.MIME, att.Filename, r.URL.Query().Get("dl") == "1")
	h := w.Header()
	h.Set("Content-Type", ct)
	h.Set("Content-Disposition", disposition)
	h.Set("X-Content-Type-Options", "nosniff")
	// Content-addressed bytes never change, but the LINK is short-lived and
	// per-user, so the cache must be private.
	h.Set("Cache-Control", "private, max-age=600, immutable")
	h.Set("ETag", `"`+att.SHA256+`"`)
	// The service-wide API CSP is `default-src 'none'`, which is right for JSON
	// but would blank the page if a user pasted this URL into the address bar.
	// (As a subresource the CSP on an image/video response is ignored anyway.)
	// SecurityHeaders uses setdefault semantics, so this Set wins.
	h.Set("Content-Security-Policy",
		"default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; sandbox")
	// NOT Cross-Origin-Resource-Policy: same-origin — the desktop renderer runs
	// on an app:// origin and would be blocked from loading its own attachments.

	// ServeContent gives us Range/206 (video scrubbing), If-None-Match and
	// If-Modified-Since for free.
	http.ServeContent(w, r, "", f.ModTime(), f)
}

package api

// Call recordings: asking for one, playing it back, and hearing how it went.
//
// Three routes, and they live in three different security worlds — which is the
// reason this file exists rather than another block in calls.go:
//
//	GET  /api/v1/calls/{id}/recording   authed like every other call read.
//	GET  /recordings/{id}?t=…           NO JWT. A browser cannot put an
//	                                    Authorization header on <video src>, so
//	                                    the signed token authenticates and the
//	                                    store re-authorizes on every hit —
//	                                    exactly the attachment posture.
//	POST /livekit/webhook               NO JWT either, and not our user at all:
//	                                    this is the SFU reporting a finished
//	                                    file, authenticated by a signature over
//	                                    the body.
//
// Lifecycle helpers used from the call handlers (start/stopRecording,
// startCallRecording/stopCallRecording) live in recordings_control.go.

import (
	"errors"
	"io"
	"net/http"
	"time"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/blob"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/media"
	mw "github.com/task-board/messaging-svc/internal/middleware"
	"github.com/task-board/messaging-svc/internal/store"
)

// recordingResp is the recording plus the one thing that is not stored: a link
// minted for THIS caller, valid for MEDIA_URL_TTL_SECONDS.
type recordingResp struct {
	store.CallRecordingDTO
	URL       string `json:"url"`
	ExpiresAt string `json:"expiresAt"`
}

// getCallRecording serves GET /api/v1/calls/{id}/recording.
//
// 404 for a call with no recording is a STATE, not a failure: most calls are
// not recorded. It is also what a call the caller may not see returns, and
// deliberately so — a distinguishable answer would say whether a meeting they
// are not in was recorded.
func (s *Server) getCallRecording(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid call id")
		return
	}
	rec, err := s.store.RecordingForCall(
		r.Context(), claims.OrgID, claims.UserID, callID, store.IsOrgAdmin(claims.Roles))
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	exp := time.Now().Add(s.mediaCfg.URLTTL)
	tok := s.signer.Sign(media.Grant{
		AttachmentID: rec.ID,
		Kind:         media.KindRecording,
		OrgID:        claims.OrgID,
		UserID:       claims.UserID,
		Admin:        store.IsOrgAdmin(claims.Roles),
		Exp:          exp,
	})
	writeJSON(w, http.StatusOK, recordingResp{
		CallRecordingDTO: *rec,
		URL:              "/recordings/" + rec.ID + "?t=" + tok,
		ExpiresAt:        exp.UTC().Format(time.RFC3339),
	})
}

// downloadRecording streams the recording's bytes.
//
// Same shape as downloadMedia, and for the same reasons: the token
// authenticates, the store AUTHORIZES on every hit — so someone who loses their
// seat in the call's org stops being able to play it back at their next
// request, not at token expiry — and http.ServeContent supplies Range, which is
// what makes an hour-long video seekable instead of a single 400 MB read.
func (s *Server) downloadRecording(w http.ResponseWriter, r *http.Request) {
	clearBodyDeadlines(w)
	grant, err := s.signer.Verify(r.URL.Query().Get("t"))
	if err != nil {
		// Uniform on purpose: expired, forged and malformed are one answer.
		writeAPIError(w, r, http.StatusForbidden, CodeForbidden, "invalid or expired link")
		return
	}
	id := chi.URLParam(r, "id")
	if id != grant.AttachmentID || grant.Kind != media.KindRecording {
		writeAPIError(w, r, http.StatusForbidden, CodeForbidden, "invalid or expired link")
		return
	}
	if s.denyIfOrgSuspended(w, r, grant.OrgID) {
		return
	}
	rec, err := s.store.RecordingForPlayback(r.Context(), grant.OrgID, grant.UserID, id, grant.Admin)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	f, err := s.blobs.OpenKey(rec.StorageKey)
	if err != nil {
		// The row says READY and the bytes are not there. That is an operator
		// problem — a half-migrated volume, a bucket lifecycle rule — and the
		// viewer can only be told there is nothing to play.
		s.log.Error("recording blob missing", "recording_id", id,
			"request_id", mw.RequestIDFromContext(r.Context()), "err", err)
		writeAPIError(w, r, http.StatusNotFound, CodeNotFound, "recording not found")
		return
	}
	defer f.Close()

	h := w.Header()
	h.Set("Content-Type", rec.Mime)
	h.Set("Content-Disposition", media.ContentDisposition(true, "recording."+livekit.Extension))
	h.Set("X-Content-Type-Options", "nosniff")
	// Private: the bytes never change, but the LINK is per-user and short-lived.
	h.Set("Cache-Control", "private, max-age=600, immutable")
	h.Set("ETag", `"`+rec.ID+`"`)
	h.Set("Content-Security-Policy",
		"default-src 'none'; media-src 'self'; style-src 'unsafe-inline'; sandbox")
	http.ServeContent(w, r, "", f.ModTime(), f)
}

// livekitWebhook serves POST /livekit/webhook — the SFU telling us what
// happened in a room, and how a recording ended.
//
// Unauthenticated in the JWT sense and public by necessity: the sender is
// LiveKit, which holds no BlissWork account. What makes it safe is the
// signature over the body, checked before a byte of the payload is trusted.
//
// TWO readers, on one route because LiveKit posts every event to one URL:
//
//   - the ROOM reader (handleRoomEvent) is the authoritative answer to "who is
//     actually still in this call". Tried first, and on the Minter rather than
//     the Recorder, because it must work on a deployment with no recording at
//     all — otherwise whether somebody shows as "Busy" forever would depend on
//     whether calls happen to be recorded.
//   - the RECORDING reader settles call_recordings, unchanged.
//
// It answers 200 to everything it can authenticate, including events neither
// reader acts on. The SFU retries a non-2xx, and there is nothing to retry for
// an event about a room or a recording this deployment has no row for.
func (s *Server) livekitWebhook(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(io.LimitReader(r.Body, smallBody))
	if err != nil {
		writeErrR(w, r, http.StatusBadRequest, "unreadable body")
		return
	}
	auth := r.Header.Get("Authorization")

	// Room lifecycle first. A signature this accepts is the same signature the
	// recorder would check — one key pair, one check (livekit.verifyWebhook) —
	// so an event that is not about a room falls through to the recording path
	// without being re-authenticated against a different rule.
	// Whether the body's signature has already been checked. Tracked rather
	// than assumed: it is what decides, below, whether "recording is switched
	// off" means an authenticated event with nothing to settle (200) or a
	// deployment that cannot authenticate this POST at all (401).
	verified := false
	if s.livekit.Configured() {
		ev, err := s.livekit.ParseRoomWebhook(auth, body)
		if err != nil {
			s.log.Warn("livekit webhook rejected", "err", err,
				"request_id", mw.RequestIDFromContext(r.Context()))
			writeAPIError(w, r, http.StatusUnauthorized, CodeForbidden, "invalid webhook signature")
			return
		}
		verified = true
		if ev.Event != "" {
			s.handleRoomEvent(r.Context(), ev)
			w.WriteHeader(http.StatusOK)
			return
		}
	}

	ev, err := s.recorder.ParseWebhook(auth, body)
	if err != nil {
		// An event whose signature the room reader ALREADY accepted, on a
		// deployment that records nothing. There is no row to settle and
		// nothing to retry, so it is a 200 rather than a refusal.
		//
		// Only when `verified`. Without that check, an SFU-less deployment —
		// where nothing holds a key and nothing can be authenticated — would
		// answer 200 to an unsigned POST from anywhere, which is precisely the
		// probe this route's signature check exists to refuse.
		if verified && errors.Is(err, livekit.ErrEgressNotConfigured) {
			w.WriteHeader(http.StatusOK)
			return
		}
		// Logged at warn, not error: an unsigned POST here is somebody probing,
		// and the honest response is to refuse it without noise.
		s.log.Warn("livekit webhook rejected", "err", err,
			"request_id", mw.RequestIDFromContext(r.Context()))
		writeAPIError(w, r, http.StatusUnauthorized, CodeForbidden, "invalid webhook signature")
		return
	}
	if !ev.Ended || ev.EgressID == "" {
		w.WriteHeader(http.StatusOK)
		return
	}
	res := store.RecordingResult{
		EgressID:   ev.EgressID,
		Mime:       livekit.MimeType,
		SizeBytes:  ev.SizeBytes,
		DurationMs: ev.DurationMs,
		Error:      ev.Error,
	}
	// Egress reports where it actually wrote. Accepted only if it is still a
	// key this service would have produced — a filename from the wire becomes a
	// path on the fs backend, and validating it here is cheaper than trusting
	// the sender because the sender is usually right.
	if ev.Filename != "" && blob.ParseRecordingKey(ev.Filename) == nil {
		res.StorageKey = ev.Filename
	}
	if err := s.store.CompleteRecording(r.Context(), res); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	w.WriteHeader(http.StatusOK)
}

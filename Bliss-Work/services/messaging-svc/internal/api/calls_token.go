package api

import (
	"encoding/json"
	"errors"
	"io"
	"math"
	"net/http"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

// callTokenResp carries everything the client needs to open the room.
type callTokenResp struct {
	// State is always "JOINED" here, and "WAITING" on callWaitingResp. The two
	// responses are told apart by status code as well, but a discriminant in
	// the body is what lets the client parse one union instead of branching on
	// the transport.
	State     string `json:"state"`
	URL       string `json:"url"`
	Token     string `json:"token"`
	Room      string `json:"room"`
	Identity  string `json:"identity"`
	ExpiresAt string `json:"expiresAt"`
	Role      string `json:"role"`
}

// callWaitingResp is the waiting room: the caller belongs in this call, and the
// call has not started.
//
// It carries NO token, which is the entire enforcement. A client that ignores
// this response and tries to open the room anyway has nothing to open it with —
// the lobby is a fact about what the server issued, not a screen the client is
// trusted to display.
type callWaitingResp struct {
	State  string `json:"state"`
	CallID string `json:"callId"`
	Status string `json:"status"`
	// CanStart tells the organiser their button does something, and everyone
	// else that they are waiting on somebody. Answering it here saves the
	// client working out org and channel roles it cannot see.
	CanStart bool `json:"canStart"`
}

type callTokenReq struct {
	Mode string `json:"mode"`
}

// callToken serves POST /api/v1/calls/{id}/token — the gate in front of media,
// and the door of the waiting room.
//
// Deliberately a POST and deliberately short-lived: it mints a credential, it
// is not a cacheable read. Access is re-decided from the database on every
// refresh, which is what makes removal from a channel actually take effect.
//
// That re-decision is not free, and the waiting room is what makes the cost
// visible: everyone held in a lobby calls this again whenever they want to know
// if the call has opened. So the transition is PUSHED — startCall fans
// `call.started` out to the whole roster — and the client's timer is only a
// backstop for a dropped socket. A five-hundred person meeting waiting on a
// late host should cost approximately nothing, not five hundred access
// decisions per poll interval.
//
// Join mode is JOIN (the default), SWITCH (an explicit takeover), REFRESH (the
// current room renewing its token), or CHECK (authorization/readiness only,
// with no token or participant claim).
//
// Three outcomes, and the status code distinguishes them:
//
//	200  a token. The call is under way and the caller is in it.
//	202  the waiting room. The caller belongs here, but the call has not been
//	     started by anyone entitled to start it, so no token exists yet.
//	204  CHECK succeeded; no room token was minted.
func (s *Server) callToken(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	var req callTokenReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil && !errors.Is(err, io.EOF) {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	if req.Mode != "" && req.Mode != "JOIN" && req.Mode != "SWITCH" && req.Mode != "REFRESH" && req.Mode != "CHECK" {
		writeErr(w, http.StatusBadRequest, "invalid join mode")
		return
	}
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	if !s.livekit.Configured() {
		s.mapErrR(w, r, livekit.ErrNotConfigured)
		return
	}
	access, err := s.store.AuthorizeCallAccess(
		r.Context(), claims.OrgID, claims.UserID, callID, claims.Roles)
	if err != nil {
		// Kind is unknown here — AuthorizeCallAccess failed before it could
		// resolve one — so this is the one place CallTypeUnknown is used.
		metrics.CallAttemptTotal.WithLabelValues(metrics.CallTypeUnknown).Inc()
		metrics.CallFailedTotal.WithLabelValues(metrics.CallTypeUnknown, callFailReason(err)).Inc()
		s.mapErrR(w, r, err)
		return
	}
	if req.Mode == "CHECK" {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if access.Waiting {
		// Tell whoever could start the call that somebody is here for it —
		// once, on arrival, not on every poll that follows.
		if access.NewlyWaiting {
			s.notifyStarters(r.Context(), callID, claims.UserID)
		}
		// The only trace this endpoint left before: either outcome, so a stuck
		// client can be told apart from a client that never reached the server
		// at all without needing ad-hoc diagnostic logging re-added after the
		// fact.
		s.log.Info("call token request", "call", callID, "user", claims.UserID, "state", "WAITING")
		writeJSON(w, http.StatusAccepted, callWaitingResp{
			State:    "WAITING",
			CallID:   callID,
			Status:   access.Status,
			CanStart: access.CanStart,
		})
		return
	}
	// The room label is the member's DISPLAY NAME, not the JWT's `username` —
	// that field is the email local-part auth-svc derived at signup, so minting
	// with it put address fragments ("siddhant.shende", "mayank@example.com")
	// on the video tiles. The store resolved the real name under the caller's
	// own org scope; claims.Username remains only as the last resort for a
	// member with no projection row yet.
	callType := metrics.CallTypeFor(access.Kind)
	name := access.DisplayName
	if name == "" {
		name = claims.Username
	}
	tok, exp, err := s.livekit.Mint(livekit.Grant{
		Room:     access.CallID,
		Identity: claims.UserID,
		Name:     name,
		// Everyone on the roster may publish. A view-only role would be a
		// product decision this feature has not been asked for; the grant shape
		// already supports it when it is.
		CanPublish: true,
		// Screen sharing is granted with the room token rather than per-share:
		// LiveKit permissions are fixed for the life of a connection, so gating
		// it any later would mean reissuing a token and reconnecting in the
		// middle of a call. Who is ACTUALLY sharing, and who may stop them, is
		// tracked in call_screenshares — see store/calls_sharing.go.
		CanShareScreen: true,
		RoomAdmin:      access.Role == store.RoleHost,
	})
	if err != nil {
		metrics.CallAttemptTotal.WithLabelValues(callType).Inc()
		metrics.CallFailedTotal.WithLabelValues(callType, metrics.FailReasonLiveKitConnection).Inc()
		s.mapErrR(w, r, err)
		return
	}
	var markErr error
	if req.Mode == "REFRESH" {
		markErr = s.store.MarkJoined(r.Context(), claims.OrgID, claims.UserID, callID)
	} else {
		markErr = s.store.ClaimCallSession(r.Context(), claims.OrgID, claims.UserID, callID, req.Mode == "SWITCH")
	}
	if markErr != nil {
		metrics.CallAttemptTotal.WithLabelValues(callType).Inc()
		metrics.CallFailedTotal.WithLabelValues(callType, callFailReason(markErr)).Inc()
		s.mapErrR(w, r, markErr)
		return
	}
	metrics.CallAttemptTotal.WithLabelValues(callType).Inc()
	s.log.Info("call token request", "call", callID, "user", claims.UserID, "state", "JOINED")
	writeJSON(w, http.StatusOK, callTokenResp{
		State:     "JOINED",
		URL:       s.livekit.URL(),
		Token:     tok,
		Room:      access.CallID,
		Identity:  claims.UserID,
		ExpiresAt: exp.Format("2006-01-02T15:04:05.000Z"),
		Role:      access.Role,
	})
}

// callTelemetryReq bounds callTelemetry's accepted body to exactly three
// events. Anything else is a 400, not a new label some future client could
// invent unboundedly.
type callTelemetryReq struct {
	// Event is "reconnected", "setup_complete" or "media_quality" — see callTelemetry.
	Event string `json:"event"`
	// Reason is "reconnected"'s own bounded sub-taxonomy: "media" (LiveKit's
	// own auto-recovery) or "token_refresh" (the client's scheduled
	// disconnect()+connect() to renew its room token) — see
	// metrics.ReconnectReason*. Empty/omitted defaults to "media" so an older
	// client that predates this field keeps recording exactly what it always
	// did. Ignored for "setup_complete".
	Reason string `json:"reason,omitempty"`
	// SetupMs is required for "setup_complete", ignored otherwise: the
	// client's own measured milliseconds from requesting this call's token to
	// its LiveKit Room reporting Connected.
	SetupMs *int `json:"setupMs,omitempty"`

	// The fields below belong to "media_quality" only, and are each optional:
	// what a receiver can measure depends on what is flowing (no video tile, no
	// video numbers; no RTCP sender report yet, no sync offset). AVSyncMs is
	// SIGNED milliseconds (audio ahead of video is positive); the histogram
	// records its magnitude. Percentages are 0–100. All are bounded below.
	AVSyncMs            *float64 `json:"avSyncMs,omitempty"`
	AudioJitterBufferMs *float64 `json:"audioJitterBufferMs,omitempty"`
	VideoJitterBufferMs *float64 `json:"videoJitterBufferMs,omitempty"`
	RTTMs               *float64 `json:"rttMs,omitempty"`
	AudioLossPct        *float64 `json:"audioLossPct,omitempty"`
	VideoLossPct        *float64 `json:"videoLossPct,omitempty"`
}

// Bounds for "media_quality" — mirrored by the client (rtcTuning.ts
// QUALITY_LIMITS) and by the Rust messaging-svc. A value outside them is a 400
// for the whole sample rather than a clamped observation: a clamped value would
// silently skew the very percentiles these exist to report.
const (
	maxAVSyncAbsMs    = 5000.0
	maxJitterBufferMs = 10000.0
	maxMediaRTTMs     = 30000.0
	maxLossPct        = 100.0
)

// inRange reports whether v is unset or finite and within [lo, hi].
func inRange(v *float64, lo, hi float64) bool {
	return v == nil || (*v >= lo && *v <= hi) // NaN fails both comparisons
}

// mediaQualityObs is what one accepted media_quality sample records, already in
// the units the histograms use: SECONDS for times, a 0–1 RATIO for loss. The
// wire carries milliseconds and percent (the client's natural units); this is
// the single place they are converted, so a histogram never sees a mixed unit.
// A nil field was not in the sample. AVSyncSeconds is a magnitude — the wire
// sign (audio ahead / behind) is dropped by design.
type mediaQualityObs struct {
	AVSyncSeconds            *float64
	AudioJitterBufferSeconds *float64
	VideoJitterBufferSeconds *float64
	RTTSeconds               *float64
	AudioLossRatio           *float64
	VideoLossRatio           *float64
}

// mediaQualityObservations validates a media_quality sample and converts it.
// ok is false — and NOTHING may be recorded — when the sample carries no field
// at all or any field is out of range.
func mediaQualityObservations(req *callTelemetryReq) (obs mediaQualityObs, ok bool) {
	if req.AVSyncMs == nil && req.AudioJitterBufferMs == nil && req.VideoJitterBufferMs == nil &&
		req.RTTMs == nil && req.AudioLossPct == nil && req.VideoLossPct == nil {
		return obs, false
	}
	if !inRange(req.AVSyncMs, -maxAVSyncAbsMs, maxAVSyncAbsMs) ||
		!inRange(req.AudioJitterBufferMs, 0, maxJitterBufferMs) ||
		!inRange(req.VideoJitterBufferMs, 0, maxJitterBufferMs) ||
		!inRange(req.RTTMs, 0, maxMediaRTTMs) ||
		!inRange(req.AudioLossPct, 0, maxLossPct) ||
		!inRange(req.VideoLossPct, 0, maxLossPct) {
		return obs, false
	}
	conv := func(v *float64, f func(float64) float64) *float64 {
		if v == nil {
			return nil
		}
		x := f(*v)
		return &x
	}
	ms := func(v float64) float64 { return v / 1000 }
	pct := func(v float64) float64 { return v / 100 }
	return mediaQualityObs{
		AVSyncSeconds:            conv(req.AVSyncMs, func(v float64) float64 { return math.Abs(v) / 1000 }),
		AudioJitterBufferSeconds: conv(req.AudioJitterBufferMs, ms),
		VideoJitterBufferSeconds: conv(req.VideoJitterBufferMs, ms),
		RTTSeconds:               conv(req.RTTMs, ms),
		AudioLossRatio:           conv(req.AudioLossPct, pct),
		VideoLossRatio:           conv(req.VideoLossPct, pct),
	}, true
}

// record writes the observations. call_type is the only per-call label — media
// is "audio"/"video" — so the series count is fixed no matter how many calls,
// users or organisations report (and nothing here carries an org or user id).
func (o mediaQualityObs) record(callType string) {
	if v := o.AVSyncSeconds; v != nil {
		metrics.CallAVSyncOffsetSeconds.WithLabelValues(callType).Observe(*v)
	}
	if v := o.AudioJitterBufferSeconds; v != nil {
		metrics.CallJitterBufferSeconds.WithLabelValues(callType, "audio").Observe(*v)
	}
	if v := o.VideoJitterBufferSeconds; v != nil {
		metrics.CallJitterBufferSeconds.WithLabelValues(callType, "video").Observe(*v)
	}
	if v := o.RTTSeconds; v != nil {
		metrics.CallMediaRTTSeconds.WithLabelValues(callType).Observe(*v)
	}
	if v := o.AudioLossRatio; v != nil {
		metrics.CallMediaLossRatio.WithLabelValues(callType, "audio").Observe(*v)
	}
	if v := o.VideoLossRatio; v != nil {
		metrics.CallMediaLossRatio.WithLabelValues(callType, "video").Observe(*v)
	}
}

// maxCallSetupMs bounds what callTelemetry will record into
// CallSetupDurationSeconds. Five minutes is already far past anything a real
// join could plausibly take (the histogram's own top bucket is 30s) — this
// exists only to keep a buggy or hostile client from writing an
// observation so large it would distort percentile math for everyone else's
// dashboards, not to model a real setup time.
const maxCallSetupMs = 5 * 60 * 1000

// callTelemetry serves POST /api/v1/calls/{id}/telemetry — see
// metrics/calls.go's package doc comment for why this endpoint exists and,
// just as importantly, why it accepts only these two events. It cannot
// report a call as "connected" or "dropped": those stay derived from
// LiveKit's own webhook, because a client is not a trustworthy witness to its
// own connection outcome, only to how long things took.
//
// The caller only needs to be ON the call, same bar as callToken; GetCall's
// existing RLS-scoped visibility is enough to resolve call_type without a new
// query, and this is not sensitive data — reusing it here does not need a
// bespoke roster check.
func (s *Server) callTelemetry(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	var req callTelemetryReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	call, err := s.store.GetCallAs(r.Context(), claims.OrgID, claims.UserID, callID, claims.Roles)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	callType := metrics.CallTypeFor(call.Kind)
	switch req.Event {
	case "reconnected":
		reason := req.Reason
		if reason == "" {
			reason = metrics.ReconnectReasonMedia
		}
		if reason != metrics.ReconnectReasonMedia && reason != metrics.ReconnectReasonTokenRefresh {
			writeErr(w, http.StatusBadRequest, "unknown reconnect reason")
			return
		}
		metrics.CallReconnectTotal.WithLabelValues(callType, reason).Inc()
	case "setup_complete":
		if req.SetupMs == nil || *req.SetupMs < 0 || *req.SetupMs > maxCallSetupMs {
			writeErr(w, http.StatusBadRequest, "setupMs out of range")
			return
		}
		metrics.CallSetupDurationSeconds.WithLabelValues(callType).Observe(float64(*req.SetupMs) / 1000)
	case "media_quality":
		obs, ok := mediaQualityObservations(&req)
		if !ok {
			writeErr(w, http.StatusBadRequest, "media_quality sample out of range or empty")
			return
		}
		obs.record(callType)
	default:
		writeErr(w, http.StatusBadRequest, "unknown event")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

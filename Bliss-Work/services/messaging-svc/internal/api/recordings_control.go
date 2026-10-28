package api

// ── Lifecycle, called from the call handlers ─────────────────────────────────

import (
	"context"
	"errors"
	"net/http"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/google/uuid"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/blob"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/store"
)

// recordingStartTimeout bounds what starting a recording can add to the request
// that opened the call. Wide enough to cover startRoomWithRetry's own retry
// window (see its doc comment for why that window needs to exist at all) —
// what it really bounds is an SFU that cannot be reached, which must not
// become an unbounded "Start meeting" doing nothing.
const recordingStartTimeout = 8 * time.Second

// startRoomRetryDelays is how long to wait between attempts to start
// recording a room that does not exist YET. Short, then a little longer —
// most real connects land inside the first second or two; the tail exists for
// a slow ICE negotiation, not for a room that will never appear.
var startRoomRetryDelays = []time.Duration{
	300 * time.Millisecond,
	700 * time.Millisecond,
	1500 * time.Millisecond,
}

// startRoomWithRetry retries StartRoom while — and only while — the SFU says
// the room does not exist yet.
//
// ── Why this exists ───────────────────────────────────────────────────────
// startRecording (below) fires the instant a call is marked started, before
// the host's own browser has even requested its LiveKit token — the room
// cannot possibly exist in LiveKit yet at that point (see StartRoom's doc
// comment in internal/livekit/egress.go). A single attempt loses this race
// under NORMAL conditions, confirmed against a live deployment as a steady
// stream of 404s — this is not defensive padding for a rare failure, it is
// the fix for a race that previously always lost.
//
// Any OTHER error (misconfiguration, an unreachable SFU, an auth failure) is
// returned immediately — retrying those would only add latency to "Start
// meeting" for a failure retrying cannot fix.
func startRoomWithRetry(ctx context.Context, recorder *livekit.Recorder, room, key string) (string, error) {
	var lastErr error
	for attempt := 0; ; attempt++ {
		egressID, err := recorder.StartRoom(ctx, room, key)
		if err == nil {
			return egressID, nil
		}
		if !errors.Is(err, livekit.ErrRoomNotFound) {
			return "", err
		}
		lastErr = err
		if attempt >= len(startRoomRetryDelays) {
			return "", lastErr
		}
		select {
		case <-ctx.Done():
			return "", lastErr
		case <-time.After(startRoomRetryDelays[attempt]):
		}
	}
}

// startRecording asks the SFU to record a call that has just been opened.
//
// Best-effort BY DESIGN. It is called on the path of somebody pressing "Start
// meeting", and a recording that cannot be started must not stop the meeting
// from starting — so every failure here is logged and swallowed. What is not
// swallowed is the fact of it: nothing is written to call_recordings, so the
// call simply has no recording rather than a phantom one, and the client is
// told nothing is being recorded because nothing is.
//
// ── What is and is not recorded ──────────────────────────────────────────────
// Meetings and channel calls, never a one-to-one. A 1:1 is the closest thing
// this product has to a phone call between two people, and silently recording
// those on a deployment-wide switch is not a default anyone should be able to
// set on someone else's behalf. Everything that IS recorded says so on the call
// itself, through CallDTO.RecordingStatus.
// Returns whether a recording is now running, so the caller can say so on the
// call it is about to write back without re-reading it.
//
// The error return is nil for every best-effort failure this function already
// logs and swallows on the auto-record paths (see this function's own doc
// above) — those callers only ever look at the bool. It carries a value ONLY
// for store.ErrAlreadyRecording, so startCallRecording — the one caller that
// is answering a live HTTP request rather than firing best-effort off a call
// starting — can hand it to mapErrR and get back a 409 that says "somebody
// else's request won the race to record this call", rather than the same
// generic 503 as every other reason recording could not start.
func (s *Server) startRecording(ctx context.Context, callID, orgID, kind string) (bool, error) {
	if !s.recorder.Configured() || kind == "DIRECT" {
		return false, nil
	}
	// WithoutCancel: a client that navigates away mid-request must not leave an
	// egress running that nothing has a row for. The timeout still applies.
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), recordingStartTimeout)
	defer cancel()
	// The id is minted HERE, before anything starts, because the file name is
	// part of the request TO egress and the row has to agree with it. Naming the
	// file after the egress id instead would mean asking egress to write to a
	// path derived from an id it has not issued yet: the file lands in one place
	// and playback looks in another.
	id := uuid.Must(uuid.NewV7()).String()
	key, err := blob.RecordingKey(orgID, callID, id, livekit.Extension)
	if err != nil {
		s.log.Error("recording key", "call_id", callID, "err", err)
		return false, nil
	}
	// The room name IS the call id (see livekit.Grant.Room), so there is no
	// mapping to get wrong here either. Retried while the room does not exist
	// yet — see startRoomWithRetry's doc comment for why that is the normal
	// case here, not an edge case.
	egressID, err := startRoomWithRetry(ctx, s.recorder, callID, key)
	if err != nil {
		s.log.Error("could not start recording", "call_id", callID, "err", err)
		return false, nil
	}
	if err := s.store.StartRecording(ctx, id, callID, egressID, key); err != nil {
		// The egress is running and nothing knows about it. Stop it rather than
		// leave a recording nobody can reach writing to storage for an hour —
		// true whether we lost a genuine race (ErrAlreadyRecording) or hit any
		// other failure recording the start.
		if errors.Is(err, store.ErrAlreadyRecording) {
			if serr := s.recorder.Stop(ctx, egressID); serr != nil {
				s.log.Error("could not stop an unrecorded egress",
					"egress_id", egressID, "err", serr)
			}
			return false, store.ErrAlreadyRecording
		}
		s.log.Error("could not record that a recording started",
			"call_id", callID, "egress_id", egressID, "err", err)
		if serr := s.recorder.Stop(ctx, egressID); serr != nil {
			s.log.Error("could not stop an unrecorded egress",
				"egress_id", egressID, "err", serr)
		}
		return false, nil
	}
	return true, nil
}

// stopRecording ends the egress for a call that has ended.
//
// Also best-effort, and for a stronger reason: egress stops on its own when the
// room empties, so this is a prompt rather than the mechanism. What it does buy
// is the FAILED row when the SFU cannot be reached at all, which is the
// difference between "no recording" and a row stuck in RECORDING for ever.
func (s *Server) stopRecording(ctx context.Context, callID string) {
	if !s.recorder.Configured() {
		return
	}
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), recordingStartTimeout)
	defer cancel()
	egressID, err := s.store.LiveRecordingEgressID(ctx, callID)
	if err != nil || egressID == "" {
		if err != nil {
			s.log.Error("could not look up a running recording", "call_id", callID, "err", err)
		}
		return
	}
	if err := s.recorder.Stop(ctx, egressID); err != nil {
		s.log.Error("could not stop recording", "call_id", callID,
			"egress_id", egressID, "err", err)
		if serr := s.store.StopRecording(ctx, egressID, "egress could not be stopped"); serr != nil {
			s.log.Error("could not mark a recording stopped", "egress_id", egressID, "err", serr)
		}
	}
}

// startCallRecording serves POST /api/v1/calls/{id}/recording/start.
//
// The manual half of the same mechanism the call lifecycle uses: a host who
// wants a record of the next twenty minutes should not have to have decided
// that before the meeting opened.
//
// Hosts only, and the store says so — see AuthorizeRecordingControl. A
// deployment with no egress answers 503 rather than pretending: "recording
// started" followed by no recording is the one outcome this feature must not
// have.
func (s *Server) startCallRecording(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid call id")
		return
	}
	if !s.recorder.Configured() {
		s.mapErrR(w, r, livekit.ErrEgressNotConfigured)
		return
	}
	target, err := s.store.AuthorizeRecordingControl(r.Context(), claims.OrgID, claims.UserID, callID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	if target.Kind == "DIRECT" {
		// The same rule the automatic path enforces, stated where a request can
		// reach it: a one-to-one call is not recorded, by anybody.
		writeErrR(w, r, http.StatusBadRequest, "one-to-one calls are not recorded")
		return
	}
	started, err := s.startRecording(r.Context(), target.CallID, target.OrgID, target.Kind)
	if err != nil {
		// The only error startRecording ever returns is ErrAlreadyRecording —
		// somebody else's request won the race to record this call first. Not
		// an SFU problem, and not the generic 503 below that reads like one;
		// mapStoreError gives it its own 409, same as ErrLastOwner.
		s.mapErrR(w, r, err)
		return
	}
	if !started {
		// startRecording has already logged why. To the caller this is one
		// thing: the SFU would not start it.
		writeAPIError(w, r, http.StatusServiceUnavailable, CodeServiceUnavailable,
			"couldn't start recording")
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"recordingStatus": store.RecordingInProgress})
}

// stopCallRecording serves POST /api/v1/calls/{id}/recording/stop.
//
// POST rather than DELETE for the same reason the rest of this API prefers it:
// the edge WAF refuses bodyless write verbs on some deployments, and stopping a
// recording is not worth being the route that discovers it.
//
// Idempotent: stopping a call that is not being recorded is a no-op, not an
// error. The caller asked for a state that already holds.
func (s *Server) stopCallRecording(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErrR(w, r, http.StatusBadRequest, "invalid call id")
		return
	}
	if _, err := s.store.AuthorizeRecordingControl(
		r.Context(), claims.OrgID, claims.UserID, callID,
	); err != nil {
		s.mapErrR(w, r, err)
		return
	}
	s.stopRecording(r.Context(), callID)
	w.WriteHeader(http.StatusNoContent)
}

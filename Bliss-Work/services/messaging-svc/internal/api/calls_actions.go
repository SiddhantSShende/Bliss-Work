package api

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"time"

	"github.com/go-chi/chi/v5"

	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
)

// leaveReasonConnectionLost is the one reason a leave request may carry.
const leaveReasonConnectionLost = "connection_lost"

// startCall serves POST /api/v1/calls/{id}/start — the act the waiting room is
// waiting for.
//
// Restricted to the people canStartCallTx names: the organiser (and any host
// they appointed), an org admin of the hosting org, or an owner/admin of the
// channel a CHANNEL call belongs to. Everyone else on the roster may arrive at
// any time and will be held until one of them does this.
//
// Admission is collective and automatic. There is no per-person approval to
// make here, and deliberately no endpoint offering one: starting the call
// empties the lobby in a single statement and everyone in it is let in at once.
func (s *Server) startCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	c, admitted, rung, err := s.store.StartCall(
		r.Context(), claims.OrgID, claims.UserID, callID, claims.Roles)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	// To the WHOLE roster, not just the people who were waiting: the ones in
	// the lobby need to come in, and the ones who have not opened it yet need
	// to know it is under way. `admitted` is logged rather than used to narrow
	// this, because a client that arrives between the UPDATE and this fan-out
	// would otherwise never be told.
	s.notifyCall(r.Context(), c, events.TypeCallStarted, claims.UserID)
	// Ring whoever is still invited and hasn't joined — same mechanism
	// addCallParticipant already uses for someone added mid-call, given here
	// instead to the meeting/channel's own roster at the moment it becomes
	// answerable.
	s.ringUsers(r.Context(), c, rung, events.TypeCallRing, claims.UserID)
	// Recording begins with the call, on a deployment that records at all. The
	// response is written after it so `recordingStatus` on the call the starter
	// gets back is already true rather than arriving a refetch later.
	s.startRecordingAndReflect(r.Context(), c)
	s.log.Info("call started", "call", callID, "by", claims.UserID, "admitted", len(admitted))
	writeJSON(w, http.StatusOK, c)
}

type shareScreenReq struct {
	// One of screen / window / tab, or the displaySurface value a browser
	// reports for the same three things (monitor / window / browser).
	Source string `json:"source"`
}

// startScreenShare serves POST /api/v1/calls/{id}/share.
//
// Records what the caller has begun sharing and tells the room. The media
// itself goes to the SFU on the connection the room token already authorised —
// this is how the room AGREES on what is being shared, so that someone who
// joins mid-share is told about it instead of inferring it from whichever
// tracks happen to arrive first.
func (s *Server) startScreenShare(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	var req shareScreenReq
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, "invalid body")
		return
	}
	sh, err := s.store.StartScreenShare(
		r.Context(), claims.OrgID, claims.UserID, callID, req.Source)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	s.notifyShare(r.Context(), callID, events.TypeCallShareStarted, claims.UserID, sh.Source)
	writeJSON(w, http.StatusCreated, sh)
}

// stopScreenShare serves POST /api/v1/calls/{id}/share/stop.
//
// THE STOP CONTROL BELONGS TO THE SHARER. That requirement is met by the shape
// of this endpoint rather than by a permission check inside it: there is no
// target parameter, so it can only ever stop the caller's own share, and no
// request another participant can construct will end yours. The store and the
// RLS policy behind it hold the same line.
//
// The corresponding client rule — that the "you are sharing your screen / stop
// sharing" prompt is rendered for the sharer alone — is supported by the events
// this emits carrying `actorId`, so every other client learns a share started
// without being handed anything to stop it with.
//
// Always 204, even for a duplicate/late stop that closed nothing — see
// Store.StopScreenShare. Only announce the stop to the room when this call is
// the one that actually changed something; nobody needs to be told twice.
func (s *Server) stopScreenShare(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	stopped, err := s.store.StopScreenShare(r.Context(), claims.OrgID, claims.UserID, callID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	if stopped {
		s.notifyShare(r.Context(), callID, events.TypeCallShareStopped, claims.UserID, "")
	}
	w.WriteHeader(http.StatusNoContent)
}

// leaveCall serves POST /api/v1/calls/{id}/leave. Also serves as "give up
// waiting" — someone who leaves the lobby is no longer in it.
//
// A HOST leaving ends the call, which is why this can emit `call.ended`: the
// meeting belongs to whoever is hosting it, and the ways they actually leave —
// the hang-up button, closing the tab, navigating away — all arrive here and
// none of them press End. See store.LeaveCall.
func (s *Server) leaveCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	// An OPTIONAL body: {"reason":"connection_lost"} says the client did not
	// choose to go — its SFU connection died and the reconnect policy gave up.
	// That is recorded as a departure and nothing more; it never ends the call
	// (see store.LeaveCallConnectionLost). No body, or any other reason, is the
	// ordinary deliberate leave, exactly as before — so an older client keeps its
	// existing behaviour. A body that is present but unreadable is ignored the
	// same way rather than failing a leave: a leave must always be accepted.
	var leaveReq struct {
		Reason string `json:"reason"`
	}
	if r.Body != nil {
		_ = json.NewDecoder(io.LimitReader(r.Body, 1<<10)).Decode(&leaveReq)
	}
	leave := s.store.LeaveCall
	if leaveReq.Reason == leaveReasonConnectionLost {
		leave = s.store.LeaveCallConnectionLost
		s.log.Info("participant reported a lost connection",
			"impl", lifecycleImpl, "call_id", callID, "participant_id", claims.UserID)
	}
	recorded, wasSharing, ended, err := leave(r.Context(), claims.OrgID, claims.UserID, callID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	// The whole roster is told the call is over — that is what drops everyone
	// else out of the room rather than leaving them in one nobody is hosting.
	// Announced BEFORE the share notice is skipped: `call.ended` already says
	// the room is gone, so a separate "their share stopped" is noise.
	//
	// endedCallSideEffects, not the notify+stopRecording pair inline: this is
	// one of the four ways a call ends its own doc comment names, and closing
	// the SFU room is what makes ending authoritative instead of a database
	// fact every client is trusted to act on — a host who closes their laptop
	// rather than pressing End must not leave the room open behind them either.
	if ended != nil {
		s.endedCallSideEffects(r.Context(), ended, claims.UserID, metrics.EndReasonHostLeft)
		s.log.Info("call ended by host leaving", "call", callID, "by", claims.UserID)
		w.WriteHeader(http.StatusNoContent)
		return
	}
	// Walking out ends your share. The SFU will drop the track by itself, but
	// the room's record of who is sharing comes from these events, so a leave
	// that skipped this would leave every client showing a share that stopped.
	if wasSharing {
		s.notifyShare(r.Context(), callID, events.TypeCallShareStopped, claims.UserID, "")
	}
	// `recorded` is false on a double-submitted/retried leave (the row was
	// already closed), which would otherwise announce the same departure
	// twice — once from this request, once from the one that actually closed
	// it (or from the SFU webhook racing it, see MarkLeftFromSFU).
	if recorded {
		s.notifyParticipantLeft(r.Context(), callID, claims.UserID)
	}
	w.WriteHeader(http.StatusNoContent)
}

// declineCall serves POST /api/v1/calls/{id}/decline — an explicit "no" to a
// ring, for someone who has not joined (leaveCall is for that; see
// store.DeclineCall's doc comment for why the two are not merged). Always
// 204, even when there was no open ring to decline: see StopScreenShare for
// the same idempotent shape.
func (s *Server) declineCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	inviterID, ended, err := s.store.DeclineCall(r.Context(), claims.OrgID, claims.UserID, callID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	if inviterID != "" {
		// The one person who rang them, and nobody else — see
		// events.TypeCallDeclined's doc comment.
		c := ended
		if c == nil {
			var cerr error
			c, cerr = s.store.CallForNotify(r.Context(), callID)
			if cerr != nil {
				s.log.Warn("decline notify failed", "call", callID, "err", cerr)
				c = nil
			}
		}
		if c != nil {
			s.ringUsers(r.Context(), c, []string{inviterID}, events.TypeCallDeclined, claims.UserID)
		}
	}
	if ended != nil {
		s.endedCallSideEffects(r.Context(), ended, claims.UserID, metrics.EndReasonDeclined)
		s.log.Info("call ended by a decline", "call", callID, "by", claims.UserID)
	}
	w.WriteHeader(http.StatusNoContent)
}

// endCall serves POST /api/v1/calls/{id}/end. Hosts only; also revokes every
// outstanding join link in the same transaction.
func (s *Server) endCall(w http.ResponseWriter, r *http.Request) {
	claims, _ := auth.FromContext(r.Context())
	callID := chi.URLParam(r, "id")
	if !validUUID(callID) {
		writeErr(w, http.StatusBadRequest, "invalid call id")
		return
	}
	// One call, and it is the one AFTER the end: EndCall returns the ended row,
	// so the event carries status ENDED and a real endedAt. Reading the call
	// first and announcing that instead described a call that was still live.
	//
	// Nil means this request did not end anything — the call was already over.
	// Still a 204, because the caller asked for a state that holds; announcing
	// it a second time would tell every client the same call ended twice.
	c, err := s.store.EndCall(r.Context(), claims.OrgID, claims.UserID, callID)
	if err != nil {
		s.mapErrR(w, r, err)
		return
	}
	if c != nil {
		// Announce, stop the recording, then CLOSE THE ROOM — see
		// endedCallSideEffects for the ordering and for why deleting the room
		// is what makes ending authoritative rather than a database fact every
		// client is trusted to act on. Shared with the two ways a call now ends
		// without anybody pressing this button.
		s.endedCallSideEffects(r.Context(), c, claims.UserID, metrics.EndReasonHostEnded)
	}
	w.WriteHeader(http.StatusNoContent)
}

// closeRoom disconnects everyone still in the SFU room for a call that has
// ended. Best-effort by design: the call is already committed and every client
// has been told, so a failure here is logged rather than returned — a 500 would
// tell the organiser their End button did not work when it did.
//
// WithoutCancel: an organiser who navigates away the instant they press End
// must not leave the room open behind them. The timeout inside DeleteRoom still
// bounds it.
func (s *Server) closeRoom(callID string) {
	ctx, cancel := context.WithTimeout(context.WithoutCancel(context.Background()), roomCloseTimeout)
	defer cancel()
	if err := s.livekit.DeleteRoom(ctx, callID); err != nil {
		if errors.Is(err, livekit.ErrNotConfigured) {
			return // calling is not set up on this deployment; nothing to close
		}
		s.log.Error("could not close the room after ending the call",
			"call_id", callID, "err", err)
	}
}

// Bounds what closing the room can add to the end-call request.
const roomCloseTimeout = 6 * time.Second

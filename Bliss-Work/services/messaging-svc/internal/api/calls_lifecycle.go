package api

// Ending calls that nobody ended.
//
// Two inputs — the SFU's webhooks and a periodic sweep — and one outcome. See
// store/calls_lifecycle.go for why both are needed and what each covers; this
// file is the side of it that talks: the roster fan-out, the SFU room deletion
// and the recording stop that a call ending has always done, reused verbatim so
// a call that ends by itself ends by exactly the same amount as one a host
// ended.
//
// The periodic sweepers (RunCallSweeper/sweepOverdueCalls,
// RunRingSweeper/sweepExpiredRings/resolveExpiredRing) live in
// calls_sweepers.go.

import (
	"context"
	"time"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

// roomEventTimeout bounds the database work one webhook can do. The SFU retries
// a non-2xx, so the honest failure here is to answer slowly rather than to hang
// a connection the SFU is holding open.
const roomEventTimeout = 8 * time.Second

// handleRoomEvent applies what the SFU said about a room.
//
// Best-effort and silent to the sender: every outcome is a 200, because there
// is nothing the SFU could usefully do differently. A room it reports that this
// service has no call for is ordinary — the id is not a call id at all, or the
// call ended minutes ago — and is not logged as a failure.
//
// Runs on a context of its own rather than the request's. The work outlives the
// response by design: LiveKit closes the connection as soon as it has its 200,
// and a cancelled context there would abandon a half-applied end.
func (s *Server) handleRoomEvent(ctx context.Context, ev *livekit.RoomEvent) {
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), roomEventTimeout)
	defer cancel()

	switch ev.Event {
	case livekit.EventParticipantJoined:
		// Records WHICH connection is now current for this identity — nothing
		// else. See MarkJoinedFromSFU and, for why this matters,
		// MarkLeftFromSFU's own doc comment on session_id: a fast reconnect can
		// leave a stale participant_left for the OLD connection in flight, and
		// this is what lets that be recognised as stale instead of closing the
		// roster row on somebody who is still in the call.
		//
		// A NEW connection also restores the participant's presence — see
		// MarkJoinedFromSFUAt for why (the scheduled token refresh closes the
		// roster row of someone who is still connected).
		restored, err := s.store.MarkJoinedFromSFUAt(ctx, ev.Room, ev.Identity, ev.SID, ev.At)
		if err != nil {
			metrics.MeetingLifecycleTransitionFailuresTotal.WithLabelValues("participant_joined").Inc()
			s.log.Warn("could not record an SFU connection",
				"call_id", ev.Room, "user_id", ev.Identity, "err", err)
		} else if restored {
			s.log.Info("participant presence restored after SFU reconnection",
				"impl", lifecycleImpl, "call_id", ev.Room, "participant_id", ev.Identity,
				"sfu_event_at", ev.At)
		}

	case livekit.EventParticipantLeft:
		// Records the departure and nothing more, even when the person who
		// disconnected is the host — see MarkLeftFromSFU for why ending the
		// call here would take a meeting away from everyone in it because its
		// organiser reloaded the page. A host who really has gone is closed by
		// the sweeper a grace period later.
		//
		// The one thing this DOES tell people in real time is that this
		// participant left (see notifyParticipantLeft) — guarded on `recorded`
		// so a reload's eventual reconnect-or-not doesn't matter here: this
		// only fires for a genuinely new departure, never for an explicit
		// /leave request that already closed the same row moments earlier.
		// LiveKit cannot distinguish a reload from a real departure either
		// way, so on a reload this is one harmless, self-correcting refetch on
		// the person's other sessions, not a lasting wrong state.
		recorded, wasSharing, err := s.store.MarkLeftFromSFU(ctx, ev.Room, ev.Identity, ev.SID)
		if err != nil {
			metrics.MeetingLifecycleTransitionFailuresTotal.WithLabelValues("participant_left").Inc()
			s.log.Warn("could not record an SFU departure",
				"call_id", ev.Room, "user_id", ev.Identity, "err", err)
			return
		}
		if !recorded {
			// Not on this roster, a stale echo, or the explicit /leave request
			// already landed on this same row. Either way, nothing new to tell.
			return
		}
		s.log.Info("participant departure recorded from the SFU",
			"impl", lifecycleImpl, "call_id", ev.Room, "participant_id", ev.Identity,
			"sfu_event_at", ev.At, "recorded_at", time.Now().UTC())
		if wasSharing {
			s.notifyShare(ctx, ev.Room, events.TypeCallShareStopped, ev.Identity, "")
		}
		s.notifyParticipantLeft(ctx, ev.Room, ev.Identity)

	case livekit.EventRoomFinished:
		ended, outcome, err := s.store.EndCallFromSFU(ctx, ev.Room, s.callReconnectGrace())
		if err != nil {
			metrics.MeetingLifecycleTransitionFailuresTotal.WithLabelValues("room_finished").Inc()
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("room_finished", metrics.CleanupError).Inc()
			s.log.Warn("could not end a call whose room finished",
				"call_id", ev.Room, "err", err)
			return
		}
		switch outcome {
		case store.RoomFinishedPresent, store.RoomFinishedInGrace:
			// Not an ending: see EndCallFromSFU. The room is gone but the call
			// is not, and ExpireEmptyCalls decides once the grace has passed.
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("room_finished", metrics.CleanupDeferred).Inc()
			s.log.Info("call kept: its SFU room finished but the call is not yet empty",
				"impl", lifecycleImpl, "call_id", ev.Room, "decision", string(outcome),
				"grace", s.callReconnectGrace())
			return
		}
		if ended == nil {
			return // already over — usually the room WE deleted on End
		}
		// No DeleteRoom here: the room is what just finished.
		metrics.MeetingCleanupOperationsTotal.WithLabelValues("room_finished", metrics.CleanupEnded).Inc()
		s.recordCallEnded(ended, metrics.EndReasonRoomFinished)
		s.notifyCall(ctx, ended, events.TypeCallEnded, "")
		s.stopRecording(ctx, ended.ID)
		s.log.Info("call ended: its room is empty and nobody has reconnected", "call_id", ev.Room)
	}
}

// lifecycleImpl names this implementation in lifecycle logs, so a log line from
// the Go service and one from the Rust service for the same call can be told
// apart (and compared) in one query.
const lifecycleImpl = "go"

// unexpectedEnds are the reasons nobody asked for — a rule fired, rather than a
// host acting or the schedule running out. See
// metrics.MeetingTerminatedUnexpectedlyTotal.
var unexpectedEnds = func() map[string]bool {
	m := make(map[string]bool, len(metrics.UnexpectedEndReasons))
	for _, r := range metrics.UnexpectedEndReasons {
		m[r] = true
	}
	return m
}()

// recordCallEnded counts and logs one ENDED transition. Called by the replica
// that actually performed it (the store only returns a call to its one winner),
// so neither the counters nor the log line double-count across replicas. Logs
// identifiers and states only — never a token, link or credential.
func (s *Server) recordCallEnded(c *store.CallDTO, reason string) {
	ct := metrics.CallTypeFor(c.Kind)
	metrics.MeetingTerminatedTotal.WithLabelValues(ct, reason).Inc()
	if unexpectedEnds[reason] {
		metrics.MeetingTerminatedUnexpectedlyTotal.WithLabelValues(ct, reason).Inc()
	}
	s.log.Info("call lifecycle transition",
		"impl", lifecycleImpl, "call_id", c.ID, "kind", c.Kind,
		"previous_state", "LIVE", "new_state", "ENDED",
		"termination_reason", reason, "unexpected", unexpectedEnds[reason])
}

// endedCallSideEffects is everything that happens once a call is ENDED in the
// database, in the order the End button already did it.
//
// Extracted so the four ways a call can now end — a host pressing End, a host
// leaving, the sweeper reaching its scheduled end, and the sweeper finding it
// hostless — cannot drift into telling different people, or leaving the room
// open on some of them.
// Ordering is load-bearing: stopRecording first so egress finalises its file
// instead of being cut off mid-write by the room going away.
//
// reason is one of metrics.EndReason*: every ending states why, so the counters
// and the transition log cannot drift from the code paths that cause them.
func (s *Server) endedCallSideEffects(ctx context.Context, c *store.CallDTO, actorID, reason string) {
	s.recordCallEnded(c, reason)
	s.notifyCall(ctx, c, events.TypeCallEnded, actorID)
	s.stopRecording(ctx, c.ID)
	s.closeRoom(c.ID)
}

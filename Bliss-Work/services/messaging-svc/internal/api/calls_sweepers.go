package api

import (
	"context"
	"strings"
	"time"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

// CallSweepInterval is how often each replica looks for calls that should be
// over.
//
// Thirty seconds is the resolution of "ends at its scheduled time", and it is
// the granularity that matters: a meeting closing up to half a minute late is
// indistinguishable from one closing on time. Both queries behind it read
// partial indexes covering the OPEN calls alone, so the cost is set by how many
// calls are in progress rather than by how many there have ever been.
const CallSweepInterval = 30 * time.Second

// RunCallSweeper ends calls that should be over — those past their scheduled
// end, those left with nobody connected for longer than the reconnect grace,
// and 1:1s whose other side has gone — until ctx is cancelled.
//
// ── Why a plain ticker, in every replica ─────────────────────────────────────
// There is no leader election here and none is needed. Both sweeps take
// FOR UPDATE SKIP LOCKED, so two replicas never claim the same call, and
// endCallTx only reports a call it actually moved out of SCHEDULED/LIVE — so
// even in the race it cannot lose, the roster is told once. Duplicating the
// timer is what makes the feature survive one replica being down, which is the
// state this is most needed in.
//
// A failure is logged and the loop continues. The sweep is idempotent and runs
// again in thirty seconds, so a transient database error costs a late ending,
// never a missed one.
func (s *Server) RunCallSweeper(ctx context.Context) {
	t := time.NewTicker(CallSweepInterval)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			s.sweepOverdueCalls(ctx)
		}
	}
}

// sweepOverdueCalls runs one pass of every rule: topping up repeating meetings,
// then the four that end or start calls. Separated from the loop
// so it is testable without a clock.
//
// All three run every tick, and none short-circuits another: a call can be
// overdue AND hostless (though not also due — activating requires SCHEDULED,
// which the other two never leave a call in), and whichever query claims a row
// first is the one that acts on it while the others simply find nothing. They
// are separate queries rather than one because they are separate reasons, and
// the log line has to be able to say which.
func (s *Server) sweepOverdueCalls(ctx context.Context) {
	// First, so an occurrence that has just come inside the horizon and is
	// already due is started by THIS tick rather than the next one. Silent: a
	// repeating meeting announced itself when it was created, and each
	// occurrence announces itself when it starts, below.
	advanced, err := s.store.TopUpDueSeries(ctx, store.SeriesSweepLimit)
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "series", "err", err)
	}
	if advanced > 0 {
		s.log.Info("meeting series topped up", "series", advanced)
	}

	due, err := s.store.ActivateDueCalls(ctx, store.DueSweepLimit)
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "due", "err", err)
	}
	for _, a := range due {
		c := a.Call
		// No actor: nobody did this, the clock did — same convention the
		// ending rules below use for actorID, from the other end of a call's
		// life.
		s.notifyCall(ctx, c, events.TypeCallStarted, "")
		// Ring whoever is still invited and hasn't joined — the clock-started
		// equivalent of startCall's own ringUsers call below. ActorID is the
		// call's creator (there is no "caller" here), so the invitee's popup
		// can still say whose meeting is starting.
		s.ringUsers(ctx, c, a.Rung, events.TypeCallRing, c.CreatedBy)
		// A call the clock starts records with a deployment that records at
		// all, exactly like one a host starts by hand (startCall). No response
		// DTO to attach RecordingStatus to here, unlike startCall's own use of
		// this — just log a failure to start it.
		if _, err := s.startRecording(ctx, c.ID, c.OrgID, c.Kind); err != nil {
			s.log.Warn("call sweep: recording failed to start", "call_id", c.ID, "err", err)
		}
		s.log.Info("call started: it reached its scheduled start",
			"call_id", c.ID, "kind", c.Kind, "scheduled_at", c.ScheduledAt)
	}

	overdue, err := s.store.ExpireOverdueCalls(ctx, store.OverdueSweepLimit)
	s.sweepDecision("overdue", len(overdue), err)
	for _, c := range overdue {
		// No actor: nobody did this, the clock did. The empty actorId is what
		// lets a client tell "the organiser ended it" from "it ran out of
		// time" without a second event type.
		s.endedCallSideEffects(ctx, c, "", metrics.EndReasonScheduledEnd)
		s.log.Info("call ended: it reached its scheduled end",
			"call_id", c.ID, "kind", c.Kind, "ends_at", c.EndsAt)
	}

	// "10 minutes left". After the overdue sweep so a call that has just ended is
	// never warned, and before the hostless/abandoned rules, which are about
	// calls that are already being closed for other reasons.
	s.warnEndingSoon(ctx)

	// Lost-webhook reconciliation, BEFORE the empty-call rule below so a phantom
	// closed here is already counted as a departure when that rule looks. It
	// only ever closes roster rows; whether the call is then empty is still the
	// next rule's decision, a full grace later.
	s.reconcilePresence(ctx)

	// A failure in one of the rules below is logged and counted, and the rules
	// after it STILL RUN — an earlier version returned here, so one failing
	// query (the hostless rule, say) silently switched off the empty-call and
	// abandoned rules behind it for as long as it kept failing.
	hostless, err := s.store.ExpireHostlessCalls(ctx, store.HostGracePeriod, store.OverdueSweepLimit)
	s.sweepDecision("hostless", len(hostless), err)
	for _, c := range hostless {
		s.endedCallSideEffects(ctx, c, "", metrics.EndReasonOneToOneGone)
		s.log.Info("call ended: the other side of a 1:1 has been gone longer than the grace period",
			"call_id", c.ID, "kind", c.Kind, "grace", store.HostGracePeriod)
	}

	abandoned, err := s.store.ExpireAbandonedCalls(ctx, store.AbandonedCallAfter, store.OverdueSweepLimit)
	s.sweepDecision("abandoned", len(abandoned), err)
	for _, c := range abandoned {
		s.endedCallSideEffects(ctx, c, "", metrics.EndReasonAbandoned)
		s.log.Info("call ended: nobody has been in it, and it has no scheduled end",
			"call_id", c.ID, "kind", c.Kind, "idle", store.AbandonedCallAfter)
	}

	grace := s.callReconnectGrace()
	emptied, err := s.store.ExpireEmptyCalls(ctx, grace, store.OverdueSweepLimit)
	s.sweepDecision("empty", len(emptied), err)
	for _, c := range emptied {
		s.endedCallSideEffects(ctx, c, "", metrics.EndReasonEmpty)
		s.log.Info("call ended: nobody has been connected to it longer than the reconnect grace period",
			"call_id", c.ID, "kind", c.Kind, "grace", grace)
	}

	if n, err := s.store.CountLiveCalls(ctx); err != nil {
		s.log.Warn("call sweep failed", "rule", "active_gauge", "err", err)
	} else {
		metrics.ActiveMeetings.Set(float64(n))
	}
}

// sweepDecision counts one cleanup rule's outcome for the pass and logs a
// failure. A rule that found nothing to do is not counted: a metric that ticks
// every thirty seconds per rule per replica says nothing.
func (s *Server) sweepDecision(rule string, ended int, err error) {
	if err != nil {
		metrics.MeetingCleanupOperationsTotal.WithLabelValues(rule, metrics.CleanupError).Inc()
		metrics.MeetingLifecycleTransitionFailuresTotal.WithLabelValues(rule).Inc()
		s.log.Warn("call sweep failed", "rule", rule, "err", err)
		return
	}
	if ended > 0 {
		metrics.MeetingCleanupOperationsTotal.WithLabelValues(rule, metrics.CleanupEnded).Add(float64(ended))
	}
}

// ringSweepInterval is how often each replica looks for a ring that has gone
// unanswered — its own, much tighter ticker rather than a share of
// CallSweepInterval's thirty seconds.
//
// A 30-second (DirectRingTimeout) or 20-second (AdditionalInviteRingTimeout)
// ring timeout is a UX promise made in seconds, not in "within the minute" —
// riding on CallSweepInterval would let the real worst case run to ring
// timeout PLUS thirty more seconds before anyone is told, which is the
// resolution that is fine for "a meeting closing up to half a minute late"
// (see CallSweepInterval's own doc comment) and is not fine for a caller
// watching a ring. Two seconds keeps that worst case at ring timeout plus
// two, for a check that is as cheap as the others: both the claim and the
// resolution read the one partial index on open rings (see migration
// 0039's call_participants_ring_expires_at_idx).
const ringSweepInterval = 2 * time.Second

// RunRingSweeper resolves rings that have gone unanswered — see
// store.ExpireRingingInvitations — until ctx is cancelled.
//
// Separate from RunCallSweeper/sweepOverdueCalls for exactly the reason
// ringSweepInterval's doc comment gives: the OTHER sweeps' thirty-second
// resolution is deliberate (see RunCallSweeper's own doc comment on why that
// is safe to run on every replica concurrently); the same reasoning for
// running on every replica, with no leader election, applies here
// unchanged — FOR UPDATE SKIP LOCKED is what makes two tickers, in two
// replicas, never claim the same row.
func (s *Server) RunRingSweeper(ctx context.Context) {
	t := time.NewTicker(ringSweepInterval)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			s.sweepExpiredRings(ctx)
		}
	}
}

// sweepExpiredRings runs one pass of the ring-expiry sweep. Separated from
// the loop so it is testable without a clock, same as sweepOverdueCalls.
func (s *Server) sweepExpiredRings(ctx context.Context) {
	expiredRings, err := s.store.ExpireRingingInvitations(ctx, store.RingExpirySweepLimit)
	if err != nil {
		s.log.Warn("ring sweep failed", "err", err)
		return
	}
	for _, r := range expiredRings {
		s.resolveExpiredRing(ctx, r)
	}
}

// resolveExpiredRing tells both sides of a ring nobody answered in time —
// the inviter that the invitee did not answer, the invitee that they missed
// a call — and, when ExpireRingingInvitations ended the call over it, runs
// the same side effects every other ending path does.
//
// ActorID/ActorName are deliberately asymmetric between the two events: the
// inviter's toast needs the INVITEE's name ("X did not answer") and the
// invitee's notification needs the INVITER's name ("You missed a call from
// X") — see events.TypeCallNoAnswer and events.TypeCallMissed.
func (s *Server) resolveExpiredRing(ctx context.Context, r store.ExpiredRing) {
	c := r.Ended
	if c == nil {
		var err error
		c, err = s.store.CallForNotify(ctx, r.CallID)
		if err != nil {
			s.log.Warn("ring expiry notify failed", "call", r.CallID, "err", err)
			return
		}
	}
	if r.InviterID != "" {
		s.ringUsers(ctx, c, []string{r.InviterID}, events.TypeCallNoAnswer, r.InviteeID)
	}
	s.ringUsers(ctx, c, []string{r.InviteeID}, events.TypeCallMissed, r.InviterID)
	if r.Ended != nil {
		s.endedCallSideEffects(ctx, r.Ended, "", metrics.EndReasonRingUnanswered)
		s.log.Info("call ended: the only ring on it went unanswered",
			"call_id", r.CallID, "invitee", r.InviteeID)
	} else {
		s.log.Info("call ring expired unanswered", "call_id", r.CallID, "invitee", r.InviteeID)
	}
}

// warnEndingSoon tells everyone currently in a call that it has ten minutes
// left. The claim in ClaimEndingSoonCalls makes it once per end time across
// replicas; an emit that fails is un-claimed so the next tick retries it rather
// than losing the notice.
func (s *Server) warnEndingSoon(ctx context.Context) {
	calls, err := s.store.ClaimEndingSoonCalls(ctx, store.EndingWarnWindow, store.OverdueSweepLimit)
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "ending_soon", "err", err)
		return
	}
	for _, c := range calls {
		if err := s.store.EmitCallLifecycle(ctx, c, store.CallNotice{Type: events.TypeCallEndingSoon}); err != nil {
			s.log.Warn("call ending notice failed; will retry", "call_id", c.ID, "err", err)
			if rerr := s.store.ReleaseEndingWarning(ctx, c.ID); rerr != nil {
				s.log.Warn("call ending notice could not be released", "call_id", c.ID, "err", rerr)
			}
			continue
		}
		s.log.Info("call ending soon notice sent", "call_id", c.ID, "ends_at", c.EndsAt)
	}
}

// participantLister is the part of the SFU the reconciler needs.
type participantLister interface {
	ListParticipants(ctx context.Context, room string) ([]livekit.RoomParticipant, error)
}

// sfuTimeout bounds one ListParticipants call; a slow SFU must not stall the sweep.
const sfuTimeout = 5 * time.Second

// reconcilePresence closes roster rows the SFU has stopped listing — see
// store/calls_reconcile.go for the rules, which this only drives.
//
// The one thing it adds is the discipline about the SFU: a listing that fails,
// for any reason, means NOTHING happens to that call this pass. Not
// "nobody is here" — unknown.
func (s *Server) reconcilePresence(ctx context.Context) {
	if s.presenceReconcileOff {
		return
	}
	var lister participantLister = s.sfuLister
	if lister == nil {
		if !s.livekit.Configured() {
			return // calls on the SFU are not in use on this deployment
		}
		lister = s.livekit
	}
	ids, err := s.store.ReconcileCandidates(ctx, store.ReconcileCandidateLimit)
	if err != nil {
		metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupError).Inc()
		metrics.MeetingLifecycleTransitionFailuresTotal.WithLabelValues("reconcile").Inc()
		s.log.Warn("call sweep failed", "rule", "reconcile", "err", err)
		return
	}
	grace := s.callReconnectGrace()
	for _, id := range ids {
		lctx, cancel := context.WithTimeout(ctx, sfuTimeout)
		listed, err := lister.ListParticipants(lctx, id)
		cancel()
		if err != nil {
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupSFUError).Inc()
			s.log.Warn("presence reconcile skipped: the SFU could not be asked",
				"impl", lifecycleImpl, "call_id", id, "err", err)
			continue
		}
		connected := make(map[string]struct{}, len(listed))
		validListing := true
		for _, p := range listed {
			if !p.KnownState() {
				validListing = false
				break
			}
			if p.Connected() {
				connected[strings.ToLower(p.Identity)] = struct{}{}
			}
		}
		if !validListing {
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupSFUError).Inc()
			s.log.Warn("presence reconcile skipped: the SFU returned an unknown participant state",
				"impl", lifecycleImpl, "call_id", id)
			continue
		}
		res, err := s.store.ReconcilePresence(ctx, id, connected, grace)
		if err != nil {
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupError).Inc()
			metrics.MeetingLifecycleTransitionFailuresTotal.WithLabelValues("reconcile").Inc()
			s.log.Warn("call sweep failed", "rule", "reconcile", "call_id", id, "err", err)
			continue
		}
		if res.Skipped {
			continue
		}
		if res.Marked > 0 {
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupMarked).Add(float64(res.Marked))
		}
		if res.Confirmed > 0 {
			metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupConfirmed).Add(float64(res.Confirmed))
		}
		if res.Marked > 0 || res.Confirmed > 0 {
			s.log.Info("presence reconcile observed",
				"impl", lifecycleImpl, "call_id", id, "marked_absent", res.Marked, "confirmed_present", res.Confirmed,
				"sfu_connected", len(connected))
		}
		for _, c := range res.Closed {
			s.log.Info("presence reconcile closed a phantom participant: the SFU has not listed them for the whole reconnect grace",
				"impl", lifecycleImpl, "call_id", id, "participant_id", c.UserID, "grace", grace)
			if c.WasSharing {
				s.notifyShare(ctx, id, events.TypeCallShareStopped, c.UserID, "")
			}
			s.notifyParticipantLeft(ctx, id, c.UserID)
		}
	}
}

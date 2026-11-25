package api

import (
	"context"
	"time"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/store"
)

// callSweepInterval is how often each replica looks for calls that should be
// over.
//
// Thirty seconds is the resolution of "ends at its scheduled time", and it is
// the granularity that matters: a meeting closing up to half a minute late is
// indistinguishable from one closing on time. Both queries behind it read
// partial indexes covering the OPEN calls alone, so the cost is set by how many
// calls are in progress rather than by how many there have ever been.
const callSweepInterval = 30 * time.Second

// RunCallSweeper ends calls that should be over — those past their scheduled
// end, and those whose organiser has gone — until ctx is cancelled.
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
	t := time.NewTicker(callSweepInterval)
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
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "overdue", "err", err)
	}
	for _, c := range overdue {
		// No actor: nobody did this, the clock did. The empty actorId is what
		// lets a client tell "the organiser ended it" from "it ran out of
		// time" without a second event type.
		s.endedCallSideEffects(ctx, c, "")
		s.log.Info("call ended: it reached its scheduled end",
			"call_id", c.ID, "kind", c.Kind, "ends_at", c.EndsAt)
	}

	// "10 minutes left". After the overdue sweep so a call that has just ended is
	// never warned, and before the hostless/abandoned rules, which are about
	// calls that are already being closed for other reasons.
	s.warnEndingSoon(ctx)

	hostless, err := s.store.ExpireHostlessCalls(ctx, store.HostGracePeriod, store.OverdueSweepLimit)
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "hostless", "err", err)
		return
	}
	for _, c := range hostless {
		s.endedCallSideEffects(ctx, c, "")
		s.log.Info("call ended: its host has been gone longer than the grace period",
			"call_id", c.ID, "kind", c.Kind, "grace", store.HostGracePeriod)
	}

	abandoned, err := s.store.ExpireAbandonedCalls(ctx, store.AbandonedCallAfter, store.OverdueSweepLimit)
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "abandoned", "err", err)
		return
	}
	for _, c := range abandoned {
		s.endedCallSideEffects(ctx, c, "")
		s.log.Info("call ended: nobody has been in it, and it has no scheduled end",
			"call_id", c.ID, "kind", c.Kind, "idle", store.AbandonedCallAfter)
	}

	emptied, err := s.store.ExpireEmptyConferences(ctx, store.ConferenceEmptyGracePeriod, store.OverdueSweepLimit)
	if err != nil {
		s.log.Warn("call sweep failed", "rule", "empty_conference", "err", err)
		return
	}
	for _, c := range emptied {
		s.endedCallSideEffects(ctx, c, "")
		s.log.Info("call ended: an ad-hoc conference has had nobody in it longer than the grace period",
			"call_id", c.ID, "kind", c.Kind, "grace", store.ConferenceEmptyGracePeriod)
	}
}

// ringSweepInterval is how often each replica looks for a ring that has gone
// unanswered — its own, much tighter ticker rather than a share of
// callSweepInterval's thirty seconds.
//
// A 30-second (DirectRingTimeout) or 20-second (AdditionalInviteRingTimeout)
// ring timeout is a UX promise made in seconds, not in "within the minute" —
// riding on callSweepInterval would let the real worst case run to ring
// timeout PLUS thirty more seconds before anyone is told, which is the
// resolution that is fine for "a meeting closing up to half a minute late"
// (see callSweepInterval's own doc comment) and is not fine for a caller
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
		s.endedCallSideEffects(ctx, r.Ended, "")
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

package api

import (
	"context"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/store"
)

// ── Notification helpers ─────────────────────────────────────────────────────
//
// Both go through the transactional outbox rather than talking to ws-gateway
// directly. That matters for the cross-org case: the gateway's Kafka fan-out
// routes purely by the event's `members` list and has never inspected orgs, so
// a meeting notification reaches an external participant with no change to the
// gateway at all. The same-org rule stays exactly where it was, on the RTC
// signaling path, which calls do not use now that media goes to the SFU.
//
// Failures are logged, not returned: the call itself is already committed, and
// refusing the request because a notification did not fan out would turn a
// cosmetic problem into a broken feature. Clients also refetch on reconnect.

// notifyCall tells the whole roster something happened.
func (s *Server) notifyCall(ctx context.Context, c *store.CallDTO, evtType, actorID string) {
	if err := s.store.EmitCallLifecycle(ctx, c, store.CallNotice{
		Type:    evtType,
		ActorID: actorID,
	}); err != nil {
		s.log.Warn("call notify failed", "call", c.ID, "type", evtType, "err", err)
	}
}

// ringUsers notifies a specific subset — the person just added, rather than
// everyone already in the room.
func (s *Server) ringUsers(ctx context.Context, c *store.CallDTO, users []string, evtType, actorID string) {
	if len(users) == 0 {
		return
	}
	if err := s.store.EmitCallLifecycle(ctx, c, store.CallNotice{
		Type:       evtType,
		ActorID:    actorID,
		Recipients: users,
	}); err != nil {
		s.log.Warn("call ring failed", "call", c.ID, "type", evtType, "err", err)
	}
}

// notifyStarters tells the people who could start this call that somebody has
// turned up for it.
//
// Addressed to them alone, and NOT an approval request — there is nothing to
// approve. It exists because the alternative is an organiser sitting in another
// window with no idea their meeting has an audience, while the audience waits
// on them.
//
// Re-reads the call rather than taking one, because the caller here is the
// token endpoint, which has no CallDTO in hand and should not pay for one on
// the polling path that does not need it.
func (s *Server) notifyStarters(ctx context.Context, callID, waiterID string) {
	starters, err := s.store.CallStarterIDs(ctx, callID)
	if err != nil {
		s.log.Warn("call waiting notify failed", "call", callID, "err", err)
		return
	}
	// Whoever arrived is not told they arrived, even if they could have
	// started it themselves — which they cannot, since a caller who CanStart is
	// never recorded as waiting in the first place.
	starters = withoutID(starters, waiterID)
	if len(starters) == 0 {
		return
	}
	c, err := s.store.CallForNotify(ctx, callID)
	if err != nil {
		s.log.Warn("call waiting notify failed", "call", callID, "err", err)
		return
	}
	if err := s.store.EmitCallLifecycle(ctx, c, store.CallNotice{
		Type:       events.TypeCallWaiting,
		ActorID:    waiterID,
		Recipients: starters,
	}); err != nil {
		s.log.Warn("call waiting notify failed", "call", callID, "err", err)
	}
}

// notifyShare tells the room that a screen share started or stopped.
//
// Everyone in the call is told, including the sharer — their own client needs
// the confirmation, and every other client needs to know a tile is coming. What
// distinguishes them is `actorId`: it names the one person whose screen this
// is, and therefore the only person whose UI should offer to stop it.
func (s *Server) notifyShare(ctx context.Context, callID, evtType, actorID, source string) {
	c, err := s.store.CallForNotify(ctx, callID)
	if err != nil {
		s.log.Warn("share notify failed", "call", callID, "type", evtType, "err", err)
		return
	}
	if err := s.store.EmitCallLifecycle(ctx, c, store.CallNotice{
		Type:        evtType,
		ActorID:     actorID,
		ShareSource: source,
	}); err != nil {
		s.log.Warn("share notify failed", "call", callID, "type", evtType, "err", err)
	}
}

// notifyParticipantLeft tells the room someone left it, without ending it.
//
// Addressed to the remaining roster (so a participant count updates promptly)
// AND the leaver themselves (so their OTHER open sessions/devices learn they
// are not on this call anymore) — LiveParticipantIDs alone would miss the
// leaver, since their own row's left_at is already set by the time this runs.
func (s *Server) notifyParticipantLeft(ctx context.Context, callID, leaverID string) {
	c, err := s.store.CallForNotify(ctx, callID)
	if err != nil {
		s.log.Warn("participant-left notify failed", "call", callID, "err", err)
		return
	}
	live, err := s.store.LiveParticipantIDs(ctx, callID)
	if err != nil {
		s.log.Warn("participant-left notify failed", "call", callID, "err", err)
		return
	}
	if err := s.store.EmitCallLifecycle(ctx, c, store.CallNotice{
		Type:       events.TypeCallParticipantLeft,
		ActorID:    leaverID,
		Recipients: append(live, leaverID),
	}); err != nil {
		s.log.Warn("participant-left notify failed", "call", callID, "err", err)
	}
}

// withoutID returns ids with one value removed.
func withoutID(ids []string, drop string) []string {
	out := make([]string, 0, len(ids))
	for _, id := range ids {
		if id != drop {
			out = append(out, id)
		}
	}
	return out
}

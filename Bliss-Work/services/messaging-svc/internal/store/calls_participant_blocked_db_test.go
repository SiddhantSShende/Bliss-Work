package store

// AddParticipant's and ScheduleMeeting's block enforcement (P0-A's group-call
// gap), against a real Postgres with RLS actually enforcing.
//
// ── Why a roster check, not a caller check ──────────────────────────────────
// CallInviteAllowed / CreateDirectCall close the direct-ring door: a blocked
// pair can never ring each other. But nothing stopped a THIRD party — who has
// no block relationship with anyone — from widening an existing call's roster
// to include both halves of a blocked pair, seating them in the same LiveKit
// room by a door that never asked "does this conflict with anyone already
// here." The scenario these tests pin down: A blocks B; A and C are already
// in a live call; C (not blocked by anyone) adds B. Checking only the CALLER
// (C) against the invitee (B) would miss this entirely, because C is not one
// of the two people at risk — see participantBlockConflict's doc comment in
// calls.go.
//
// ── Running it ───────────────────────────────────────────────────────────────
// Opt-in, same harness as calls_blocked_db_test.go and calls_lifecycle_db_test.go:
//
//	MESSAGING_TEST_DATABASE_URL='postgres://messaging_user:pw@127.0.0.1:5599/postgres' \
//	  go test ./internal/store/ -run 'TestAddParticipant|TestScheduleMeeting' -v

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/google/uuid"
)

// seedThree seeds three org-mates in user_projection for the roster tests.
func seedThree(t *testing.T, s *Store, orgID string) (a, b, c string) {
	t.Helper()
	a = uuid.Must(uuid.NewV7()).String()
	b = uuid.Must(uuid.NewV7()).String()
	c = uuid.Must(uuid.NewV7()).String()
	seedUser(t, s, orgID, a, "user-a", "A")
	seedUser(t, s, orgID, b, "user-b", "B")
	seedUser(t, s, orgID, c, "user-c", "C")
	return a, b, c
}

// ── AddParticipant ───────────────────────────────────────────────────────────

// The P0-A follow-up scenario and its variations: A and C are already in a
// live call, and C — who has no block relationship with anyone — tries to add
// B. Each case names a different pair as the one with a block between them
// (or no block at all); the add must be refused whenever ANY pair in the
// resulting roster has a block, even though the caller (C) is not always one
// of the blocked pair — the roster check subsumes the caller as one of the
// participants it examines, same as bool_or(blocked) catches either
// direction of a block the same way CreateDirectCall's check already does.
func TestAddParticipant_BlockEnforcement(t *testing.T) {
	cases := []struct {
		name string
		// block picks which two of (a, b, c) have a block between them, in
		// (blocker, blocked) order; nil means no block anywhere in the roster.
		block         func(a, b, c string) (blocker, blocked string)
		wantForbidden bool
	}{
		{
			name:          "invitee blocked by an existing participant",
			block:         func(a, b, _ string) (string, string) { return a, b },
			wantForbidden: true,
		},
		{
			name:          "existing participant blocked by invitee",
			block:         func(a, b, _ string) (string, string) { return b, a },
			wantForbidden: true,
		},
		{
			name:          "invitee blocked by caller",
			block:         func(_, b, c string) (string, string) { return c, b },
			wantForbidden: true,
		},
		{
			name:          "no block anywhere in the roster",
			wantForbidden: false,
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			s := lifecycleStore(t)
			ctx := context.Background()
			orgID := uuid.Must(uuid.NewV7()).String()
			a, b, c := seedThree(t, s, orgID)

			call, err := s.CreateDirectCall(ctx, orgID, a, c, "", "video", nil, nil)
			if err != nil {
				t.Fatalf("CreateDirectCall(a,c): %v", err)
			}
			if tc.block != nil {
				blocker, blocked := tc.block(a, b, c)
				if err := s.Block(ctx, orgID, blocker, blocked); err != nil {
					t.Fatalf("block: %v", err)
				}
			}

			err = s.AddParticipant(ctx, orgID, c, call.ID, b)
			if tc.wantForbidden {
				if !errors.Is(err, ErrForbidden) {
					t.Fatalf("AddParticipant = %v, want ErrForbidden", err)
				}
			} else if err != nil {
				t.Fatalf("AddParticipant = %v, want success", err)
			}
		})
	}
}

// An unblock must actually restore the ability to widen the roster, not just
// the ability to ring directly.
func TestAddParticipant_SucceedsAfterUnblock(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	a, b, c := seedThree(t, s, orgID)

	call, err := s.CreateDirectCall(ctx, orgID, a, c, "", "video", nil, nil)
	if err != nil {
		t.Fatalf("CreateDirectCall(a,c): %v", err)
	}
	if err := s.Block(ctx, orgID, a, b); err != nil {
		t.Fatalf("a blocks b: %v", err)
	}
	if err := s.AddParticipant(ctx, orgID, c, call.ID, b); !errors.Is(err, ErrForbidden) {
		t.Fatalf("add while blocked = %v, want ErrForbidden", err)
	}

	if err := s.Unblock(ctx, orgID, a, b); err != nil {
		t.Fatalf("unblock: %v", err)
	}
	if err := s.AddParticipant(ctx, orgID, c, call.ID, b); err != nil {
		t.Fatalf("add after unblock: %v, want success", err)
	}
}

// A participant who already LEFT the call must not veto a re-add of someone
// else — only CURRENTLY active participants (left_at IS NULL) count toward
// the roster conflict, the same as the roster a LiveKit room admission would
// actually reflect. c (a non-host participant, so leaving does not end the
// call) blocks b and then leaves; a (the still-active host) can then add b.
func TestAddParticipant_LeftParticipantsBlockDoesNotBlockNewAdd(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	a, b, c := seedThree(t, s, orgID)

	call, err := s.CreateDirectCall(ctx, orgID, a, c, "", "video", nil, nil)
	if err != nil {
		t.Fatalf("CreateDirectCall(a,c): %v", err)
	}
	if err := s.Block(ctx, orgID, c, b); err != nil {
		t.Fatalf("c blocks b: %v", err)
	}
	if _, _, _, err := s.LeaveCall(ctx, orgID, c, call.ID); err != nil {
		t.Fatalf("c (non-host) leaves: %v", err)
	}

	if err := s.AddParticipant(ctx, orgID, a, call.ID, b); err != nil {
		t.Fatalf("add after the blocking participant left: %v, want success", err)
	}
}

// Cross-org refusal (pre-existing behavior) must survive unchanged: it is
// checked before the block conflict, so a cross-org invitee is refused for
// that reason regardless of any block state.
func TestAddParticipant_CrossOrgStillRefused(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgA := uuid.Must(uuid.NewV7()).String()
	orgB := uuid.Must(uuid.NewV7()).String()
	a := uuid.Must(uuid.NewV7()).String()
	c := uuid.Must(uuid.NewV7()).String()
	outsider := uuid.Must(uuid.NewV7()).String()
	seedUser(t, s, orgA, a, "a", "A")
	seedUser(t, s, orgA, c, "c", "C")
	seedUser(t, s, orgB, outsider, "outsider", "Outsider")

	call, err := s.CreateDirectCall(ctx, orgA, a, c, "", "video", nil, nil)
	if err != nil {
		t.Fatalf("CreateDirectCall(a,c): %v", err)
	}
	if err := s.AddParticipant(ctx, orgA, c, call.ID, outsider); !errors.Is(err, ErrForbidden) {
		t.Fatalf("cross-org AddParticipant = %v, want ErrForbidden (unchanged pre-existing behavior)", err)
	}
}

// ── ScheduleMeeting ──────────────────────────────────────────────────────────

// An up-front invitee list is AddParticipant called in a loop, so a block
// anywhere in the resulting roster must refuse the whole schedule, not just
// skip the conflicting pair — whether the block is between two NAMED INVITEES
// (neither of which is the host) or between the HOST and a named invitee (the
// host is seated as HOST before the loop runs, so it is already an active
// participant by the time each invitee is checked). An unrelated roster with
// no block anywhere must succeed.
func TestScheduleMeeting_BlockEnforcement(t *testing.T) {
	cases := []struct {
		name string
		// block picks which two of (host, x, y) have a block between them, in
		// (blocker, blocked) order; nil means no block anywhere in the roster.
		block func(host, x, y string) (blocker, blocked string)
		// invitees picks the up-front invitee list from (x, y).
		invitees      func(x, y string) []string
		wantForbidden bool
	}{
		{
			name:          "two named invitees are blocked",
			block:         func(_, x, y string) (string, string) { return x, y },
			invitees:      func(x, y string) []string { return []string{x, y} },
			wantForbidden: true,
		},
		{
			name:          "host blocked an invitee",
			block:         func(host, x, _ string) (string, string) { return host, x },
			invitees:      func(x, _ string) []string { return []string{x} },
			wantForbidden: true,
		},
		{
			name:          "no block anywhere in the roster",
			invitees:      func(x, y string) []string { return []string{x, y} },
			wantForbidden: false,
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			s := lifecycleStore(t)
			ctx := context.Background()
			orgID := uuid.Must(uuid.NewV7()).String()
			host, x, y := seedThree(t, s, orgID)

			if tc.block != nil {
				blocker, blocked := tc.block(host, x, y)
				if err := s.Block(ctx, orgID, blocker, blocked); err != nil {
					t.Fatalf("block: %v", err)
				}
			}

			call, err := s.ScheduleMeeting(ctx, orgID, host, "", "video", nil, nil, tc.invitees(x, y))
			if tc.wantForbidden {
				if !errors.Is(err, ErrForbidden) {
					t.Fatalf("ScheduleMeeting = %v, want ErrForbidden", err)
				}
				return
			}
			if err != nil {
				t.Fatalf("ScheduleMeeting = %v, want success", err)
			}
			if call == nil || call.ID == "" {
				t.Fatalf("ScheduleMeeting returned no call: %+v", call)
			}
		})
	}
}

// ── RedeemInvite ─────────────────────────────────────────────────────────────
//
// The join-by-link path is the ONLY cross-org way to widen a call's roster
// (see RedeemInvite's doc comment in calls.go), which made it exactly as able
// to seat two blocked users in the same room as AddParticipant and
// ScheduleMeeting — until it ran no check at all. These pin down the fix.

// The redeemer's link-join must be refused by the same block relationships
// AddParticipant refuses, in a direct two-person meeting (host, guest): the
// redeemer blocked by the HOST (the most direct case — nobody but the two
// blocked parties is involved), the reverse direction (the redeemer blocked
// the host, not the other way round — bool_or(blocked) must catch it the same
// way AddParticipant's does), and — the control — no block anywhere in the
// roster, where the redemption must succeed and actually seat the redeemer.
func TestRedeemInvite_BlockEnforcement(t *testing.T) {
	cases := []struct {
		name string
		// block picks which two of (host, guest) have a block between them, in
		// (blocker, blocked) order; nil means no block anywhere in the roster.
		block         func(host, guest string) (blocker, blocked string)
		wantForbidden bool
	}{
		{
			name:          "redeemer blocked by host",
			block:         func(host, guest string) (string, string) { return host, guest },
			wantForbidden: true,
		},
		{
			name:          "redeemer blocked the host",
			block:         func(host, guest string) (string, string) { return guest, host },
			wantForbidden: true,
		},
		{
			name:          "no block anywhere in the roster",
			wantForbidden: false,
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			s := lifecycleStore(t)
			ctx := context.Background()
			orgID := uuid.Must(uuid.NewV7()).String()
			host, guest, _ := seedThree(t, s, orgID)

			call, err := s.ScheduleMeeting(ctx, orgID, host, "", "video", nil, nil, nil)
			if err != nil {
				t.Fatalf("ScheduleMeeting: %v", err)
			}
			if tc.block != nil {
				blocker, blocked := tc.block(host, guest)
				if err := s.Block(ctx, orgID, blocker, blocked); err != nil {
					t.Fatalf("block: %v", err)
				}
			}
			invite, err := s.CreateInvite(ctx, orgID, host, call.ID, time.Hour, nil)
			if err != nil {
				t.Fatalf("CreateInvite: %v", err)
			}

			got, err := s.RedeemInvite(ctx, orgID, guest, invite.Token)
			if tc.wantForbidden {
				if !errors.Is(err, ErrForbidden) {
					t.Fatalf("RedeemInvite = %v, want ErrForbidden", err)
				}
				return
			}
			if err != nil {
				t.Fatalf("RedeemInvite = %v, want success", err)
			}
			found := false
			for _, p := range got.Participants {
				if p.UserID == guest {
					found = true
				}
			}
			if !found {
				t.Errorf("redeemer is not on the returned roster: %+v", got.Participants)
			}
		})
	}
}

// The blocked pair need not include the host: a THIRD party (the redeemer,
// via the host's own link) walks into a room that already holds someone who
// blocked them, even though the host — who minted the link — has no block
// relationship with either side. Same scenario TestAddParticipant_
// BlockEnforcement pins down for AddParticipant, replayed against the link
// path. Kept as its own test rather than folded into
// TestRedeemInvite_BlockEnforcement above: this scenario needs a third named
// seat (the blocker is an invited participant, not the host or the redeemer),
// not just a different (blocker, blocked) pair over the same two people.
func TestRedeemInvite_RefusedWhenRedeemerBlockedByAnotherActiveParticipant(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	host, participant, guest := seedThree(t, s, orgID)

	call, err := s.ScheduleMeeting(ctx, orgID, host, "", "video", nil, nil, []string{participant})
	if err != nil {
		t.Fatalf("ScheduleMeeting: %v", err)
	}
	if err := s.Block(ctx, orgID, participant, guest); err != nil {
		t.Fatalf("participant blocks guest: %v", err)
	}
	invite, err := s.CreateInvite(ctx, orgID, host, call.ID, time.Hour, nil)
	if err != nil {
		t.Fatalf("CreateInvite: %v", err)
	}

	if _, err := s.RedeemInvite(ctx, orgID, guest, invite.Token); !errors.Is(err, ErrForbidden) {
		t.Fatalf("guest redeeming a link into a call holding someone who blocked them = %v, want ErrForbidden", err)
	}
}

// An unblock must actually restore the ability to redeem the link, not just
// the ability to ring directly.
func TestRedeemInvite_SucceedsAfterUnblock(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	host, guest, _ := seedThree(t, s, orgID)

	call, err := s.ScheduleMeeting(ctx, orgID, host, "", "video", nil, nil, nil)
	if err != nil {
		t.Fatalf("ScheduleMeeting: %v", err)
	}
	if err := s.Block(ctx, orgID, host, guest); err != nil {
		t.Fatalf("host blocks guest: %v", err)
	}
	invite, err := s.CreateInvite(ctx, orgID, host, call.ID, time.Hour, nil)
	if err != nil {
		t.Fatalf("CreateInvite: %v", err)
	}
	if _, err := s.RedeemInvite(ctx, orgID, guest, invite.Token); !errors.Is(err, ErrForbidden) {
		t.Fatalf("redeem while blocked = %v, want ErrForbidden", err)
	}

	if err := s.Unblock(ctx, orgID, host, guest); err != nil {
		t.Fatalf("unblock: %v", err)
	}
	if _, err := s.RedeemInvite(ctx, orgID, guest, invite.Token); err != nil {
		t.Fatalf("redeem after unblock: %v, want success", err)
	}
}

package store

// Widening a 1:1 call into a group ("Add member" in a live call), against a real Postgres with RLS enforcing.
//
// The flow the phone runs: the caller's 1:1 call has a DIRECT row (LIVE, both people on the roster). Either end can
// add a third person; both ends then enter the SFU room with ONE room seat each (ClaimCallSession). The seat rule is
// what the mobile app's readiness probe must NOT trip: a JOIN token claims the seat, so probing with one made the
// later real join fail. The probe is mode CHECK (handler-level, claims nothing); this file pins the store rules the
// flow depends on.
//
//	MESSAGING_TEST_DATABASE_URL='postgres://messaging_user:pw@127.0.0.1:5599/postgres' \
//	  go test ./internal/store/ -run 'TestWidenDirectCall' -v

import (
	"context"
	"errors"
	"testing"

	"github.com/google/uuid"
)

func rosterIDs(t *testing.T, s *Store, orgID, viewer, callID string) map[string]bool {
	t.Helper()
	c, err := s.GetCall(context.Background(), orgID, viewer, callID)
	if err != nil {
		t.Fatalf("GetCall: %v", err)
	}
	out := map[string]bool{}
	for _, p := range c.Participants {
		out[p.UserID] = true
	}
	return out
}

func TestWidenDirectCall_EitherEndCanAddAndTheRosterGrows(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	caller, callee, third := seedThree(t, s, orgID)
	fourth := uuid.Must(uuid.NewV7()).String()
	seedUser(t, s, orgID, fourth, "user-d", "D")

	call, err := s.CreateDirectCall(ctx, orgID, caller, callee, "", "audio", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if call.Status != CallLive {
		t.Fatalf("a 1:1 call row must be LIVE straight away, got %q", call.Status)
	}
	// The CALLER adds one person, the CALLEE adds another.
	if err := s.AddParticipant(ctx, orgID, caller, call.ID, third); err != nil {
		t.Fatalf("caller adds: %v", err)
	}
	if err := s.AddParticipant(ctx, orgID, callee, call.ID, fourth); err != nil {
		t.Fatalf("callee adds: %v", err)
	}
	got := rosterIDs(t, s, orgID, caller, call.ID)
	for _, id := range []string{caller, callee, third, fourth} {
		if !got[id] {
			t.Errorf("roster is missing %s: %v", id, got)
		}
	}
	if len(got) != 4 {
		t.Errorf("roster has %d people, want exactly 4: %v", len(got), got)
	}
}

func TestWidenDirectCall_AddingTheSamePersonTwiceIsHarmless(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	caller, callee, third := seedThree(t, s, orgID)
	call, err := s.CreateDirectCall(ctx, orgID, caller, callee, "", "video", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 2; i++ {
		if err := s.AddParticipant(ctx, orgID, caller, call.ID, third); err != nil {
			t.Fatalf("add #%d: %v", i+1, err)
		}
	}
	if n := len(rosterIDs(t, s, orgID, caller, call.ID)); n != 3 {
		t.Fatalf("a repeated add produced %d roster rows, want 3", n)
	}
}

func TestWidenDirectCall_OutsidersAndEndedCallsAreRefused(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	caller, callee, third := seedThree(t, s, orgID)
	outsider := uuid.Must(uuid.NewV7()).String()
	seedUser(t, s, orgID, outsider, "user-x", "X")
	call, err := s.CreateDirectCall(ctx, orgID, caller, callee, "", "audio", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	// Someone who is not on the call cannot add anybody to it.
	if err := s.AddParticipant(ctx, orgID, outsider, call.ID, third); !errors.Is(err, ErrForbidden) {
		t.Fatalf("outsider adding = %v, want ErrForbidden", err)
	}
	if _, err := s.EndCall(ctx, orgID, caller, call.ID); err != nil {
		t.Fatal(err)
	}
	if err := s.AddParticipant(ctx, orgID, caller, call.ID, third); !errors.Is(err, ErrCallEnded) {
		t.Fatalf("adding to an ended call = %v, want ErrCallEnded", err)
	}
}

// Each person has ONE room seat. Whoever claims it first keeps it; a second ordinary JOIN is refused. This is why
// the mobile app's "is the room reachable?" probe has to be the CHECK mode and not a real JOIN token.
func TestWidenDirectCall_OneRoomSeatPerPerson(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	orgID := uuid.Must(uuid.NewV7()).String()
	caller, callee, _ := seedThree(t, s, orgID)
	call, err := s.CreateDirectCall(ctx, orgID, caller, callee, "", "audio", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.ClaimCallSession(ctx, orgID, caller, call.ID, false); err != nil {
		t.Fatalf("first JOIN: %v", err)
	}
	if err := s.ClaimCallSession(ctx, orgID, caller, call.ID, false); !errors.Is(err, ErrCallSessionActive) {
		t.Fatalf("second JOIN = %v, want ErrCallSessionActive", err)
	}
	// The other person's seat is their own.
	if err := s.ClaimCallSession(ctx, orgID, callee, call.ID, false); err != nil {
		t.Fatalf("callee JOIN: %v", err)
	}
}

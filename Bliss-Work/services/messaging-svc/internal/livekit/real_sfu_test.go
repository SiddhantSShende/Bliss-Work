package livekit

import (
	"context"
	"os"
	"testing"
	"time"
)

// Opt-in: against a REAL livekit-server with a participant already connected.
//
//	LIVEKIT_REAL_API=http://127.0.0.1:17880 LIVEKIT_REAL_KEY=… LIVEKIT_REAL_SECRET=… \
//	LIVEKIT_REAL_ROOM=probe-room-1 LIVEKIT_REAL_IDENTITY=guest go test ./internal/livekit -run TestRealSFU -v
//
// Skipped (loudly) when LIVEKIT_REAL_API is unset, like the database tests.
func TestRealSFUListParticipantsUsesAGrantTheServerAccepts(t *testing.T) {
	api := os.Getenv("LIVEKIT_REAL_API")
	if api == "" {
		t.Skip("LIVEKIT_REAL_API not set; see the comment above this test")
	}
	m, err := New(os.Getenv("LIVEKIT_REAL_KEY"), os.Getenv("LIVEKIT_REAL_SECRET"), "ws://unused", MinterOptions{APIURL: api})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	// A room nobody is in: the truth, not a failure.
	ps, err := m.ListParticipants(ctx, "no-such-room")
	if err != nil || len(ps) != 0 {
		t.Fatalf("an unknown room: %v, %v — want an empty list and no error", ps, err)
	}

	room, identity := os.Getenv("LIVEKIT_REAL_ROOM"), os.Getenv("LIVEKIT_REAL_IDENTITY")
	ps, err = m.ListParticipants(ctx, room)
	if err != nil {
		t.Fatalf("the real server refused our grant: %v", err)
	}
	for _, p := range ps {
		if p.Identity == identity && p.Connected() && p.State == "ACTIVE" && p.SID != "" {
			return
		}
	}
	t.Fatalf("%s not listed as a connected participant of %s: %+v", identity, room, ps)
}

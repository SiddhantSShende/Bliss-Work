package livekit

import (
	"bufio"
	"context"
	"os"
	"testing"
)

// Payloads captured from a real livekit-server v1.13.5 with real SDK participants
// (testdata/README.md) — the formats the lifecycle fix depends on, no longer assumed.

func realWebhooks(t *testing.T) []*RoomEvent {
	t.Helper()
	f, err := os.Open("testdata/real_webhooks.jsonl")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	m, err := New(testKey, testSecret, "wss://sfu.example", MinterOptions{})
	if err != nil {
		t.Fatal(err)
	}
	var out []*RoomEvent
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 1<<20), 1<<20)
	for sc.Scan() {
		body := append([]byte(nil), sc.Bytes()...)
		// The recorded Authorization expired in minutes; sign the REAL body afresh.
		ev, err := m.ParseRoomWebhook("Bearer "+signWebhook(t, body, testSecret), body)
		if err != nil {
			t.Fatalf("a real webhook was rejected: %v\n%s", err, body)
		}
		out = append(out, ev)
	}
	return out
}

func TestRealWebhooksParseWithTheEventTimeAndSession(t *testing.T) {
	evs := realWebhooks(t)
	var kinds []string
	for _, ev := range evs {
		if ev.Event == "" {
			kinds = append(kinds, "(ignored)")
			continue
		}
		kinds = append(kinds, ev.Event)
		if ev.Room != "probe-room-1" {
			t.Errorf("%s: room = %q", ev.Event, ev.Room)
		}
		if ev.At.IsZero() {
			t.Errorf("%s: the real createdAt (a quoted int64) was not read", ev.Event)
		}
		if (ev.Event == EventParticipantJoined || ev.Event == EventParticipantLeft) && (ev.Identity == "" || ev.SID == "") {
			t.Errorf("%s: identity/sid lost: %+v", ev.Event, ev)
		}
	}
	want := []string{"(ignored)", "participant_joined", "participant_joined", "participant_left", "participant_joined", "participant_left", "participant_left", "room_finished"}
	if len(kinds) != len(want) {
		t.Fatalf("events = %v, want %v", kinds, want)
	}
	for i := range want {
		if kinds[i] != want[i] {
			t.Errorf("event %d = %s, want %s", i, kinds[i], want[i])
		}
	}
}

// The race the whole fix exists for, in the real data: on a refresh reconnect the OLD session's
// departure arrives BEFORE the NEW session's join, with a different sid, and the join is not older.
func TestRealRefreshReconnectDeliversLeftBeforeJoinedWithANewSession(t *testing.T) {
	evs := realWebhooks(t)
	left, joined := evs[3], evs[4]
	if left.Event != EventParticipantLeft || joined.Event != EventParticipantJoined || left.Identity != joined.Identity {
		t.Fatalf("fixture order changed: %+v then %+v", left, joined)
	}
	if left.SID == joined.SID {
		t.Fatal("a reconnect must get a NEW sid — the stale-echo guard depends on it")
	}
	if joined.At.Before(left.At) {
		t.Fatalf("the join (%v) is older than the departure (%v)", joined.At, left.At)
	}
}

func TestRealListParticipantsAndTheEmptyRoom(t *testing.T) {
	two, err := os.ReadFile("testdata/real_list_participants_two.json")
	if err != nil {
		t.Fatal(err)
	}
	m := listParticipantsServer(t, 200, string(two), nil)
	ps, err := m.ListParticipants(context.Background(), "probe-room-1")
	if err != nil {
		t.Fatal(err)
	}
	if len(ps) != 2 {
		t.Fatalf("got %d participants from the real response, want 2", len(ps))
	}
	for _, p := range ps {
		if !p.Connected() || p.State != "ACTIVE" || p.Identity == "" || p.SID == "" {
			t.Errorf("real participant misread: %+v", p)
		}
	}

	empty, _ := os.ReadFile("testdata/real_list_participants_empty.json")
	m = listParticipantsServer(t, 200, string(empty), nil)
	ps, err = m.ListParticipants(context.Background(), "gone")
	if err != nil || len(ps) != 0 {
		t.Fatalf("a finished room must be an empty list, not an error: %v %v", ps, err)
	}
}

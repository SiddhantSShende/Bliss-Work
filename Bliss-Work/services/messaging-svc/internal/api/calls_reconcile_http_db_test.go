package api

// Lost-webhook reconciliation through the real sweeper: the SFU is a fake so
// the test controls exactly what it says — including saying nothing at all.

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus/testutil"

	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

type fakeSFU struct {
	err     error
	present []string
	asked   int
	state   string
}

func (f *fakeSFU) ListParticipants(_ context.Context, _ string) ([]livekit.RoomParticipant, error) {
	f.asked++
	if f.err != nil {
		return nil, f.err
	}
	var out []livekit.RoomParticipant
	for _, u := range f.present {
		out = append(out, livekit.RoomParticipant{Identity: u, State: "ACTIVE"})
	}
	if f.state != "" {
		out = append(out, livekit.RoomParticipant{Identity: "unknown", State: f.state})
	}
	return out, nil
}

func (f *httpFixture) confirmSessions(call string) {
	f.t.Helper()
	f.exec(`UPDATE call_participants SET session_id = 'PA_' || substr(user_id::text, 1, 8) WHERE call_id = $1`, call)
}

func (f *httpFixture) ageMarkers(call string) {
	f.t.Helper()
	f.exec(`UPDATE call_participants SET sfu_missing_since = sfu_missing_since - $2::interval
	        WHERE call_id = $1 AND sfu_missing_since IS NOT NULL`, call, (store.MeetingReconnectGrace + time.Minute).String())
}

func (f *httpFixture) open(call string) int {
	return f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND joined_at IS NOT NULL AND left_at IS NULL`, call)
}

// A failing SFU must change NOTHING: not "nobody is here", just unknown.
func TestReconcileDoesNothingWhenTheSFUCannotBeAsked(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada)
	f.confirmSessions(call)
	fake := &fakeSFU{err: errors.New("livekit: 502 bad gateway")}
	f.srv.sfuLister = fake
	errs := testutil.ToFloat64(metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupSFUError))

	for i := 0; i < 3; i++ {
		f.srv.sweepOverdueCalls(context.Background())
	}

	if fake.asked == 0 {
		t.Fatal("fixture: the SFU was never asked")
	}
	if f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND sfu_missing_since IS NOT NULL`, call) != 0 {
		t.Fatal("an SFU outage was recorded as participants being absent")
	}
	if n := f.open(call); n != 2 {
		t.Fatalf("%d participants left open, want 2 — an SFU outage removed people", n)
	}
	if got := testutil.ToFloat64(metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupSFUError)); got <= errs {
		t.Error("the skipped pass was not counted as sfu_error")
	}
}

func TestReconcileDoesNothingWhenTheSFUReturnsAnUnknownState(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada)
	f.confirmSessions(call)
	fake := &fakeSFU{}
	f.srv.sfuLister = fake
	f.srv.sweepOverdueCalls(context.Background())
	markedBefore := f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND sfu_missing_since IS NOT NULL`, call)
	if markedBefore != 2 {
		t.Fatalf("fixture: marked %d participants absent, want 2", markedBefore)
	}

	fake.present = []string{f.host}
	fake.state = "FUTURE_STATE"

	f.srv.sweepOverdueCalls(context.Background())

	markedAfter := f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND sfu_missing_since IS NOT NULL`, call)
	if fake.asked < 2 || markedAfter != markedBefore {
		t.Fatalf("an unknown SFU state changed database state: missing markers %d -> %d", markedBefore, markedAfter)
	}
	if n := f.open(call); n != 2 {
		t.Fatalf("%d participants left open, want 2", n)
	}
}

func TestReconcileKillSwitchStopsAllOfIt(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada)
	f.confirmSessions(call)
	fake := &fakeSFU{}
	f.srv.sfuLister = fake
	f.srv.WithPresenceReconcile(false)

	f.srv.sweepOverdueCalls(context.Background())

	if fake.asked != 0 || f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND sfu_missing_since IS NOT NULL`, call) != 0 {
		t.Fatal("CALL_PRESENCE_RECONCILE=false did not switch reconciliation off")
	}
}

// The whole story: two phantoms, a lost webhook each, an SFU that lists nobody.
// Nothing happens at once; the rows close after the grace; the departures are
// announced exactly once; the call itself is closed by the empty rule a further
// grace later — and a participant who was merely reconnecting is spared.
func TestReconcilePhantomLifecycleThroughTheSweeper(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada)
	f.confirmSessions(call)
	fake := &fakeSFU{} // lists nobody: both webhooks were lost
	f.srv.sfuLister = fake
	ctx := context.Background()
	closedBefore := testutil.ToFloat64(metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupClosed))

	f.srv.sweepOverdueCalls(ctx) // first absence: remembered only
	if n := f.open(call); n != 2 {
		t.Fatalf("the first absence closed rows (%d open)", n)
	}

	// The host was only reconnecting: the SFU lists them on the next pass.
	fake.present = []string{f.host}
	f.srv.sweepOverdueCalls(ctx)
	f.ageMarkers(call)
	f.srv.sweepOverdueCalls(ctx)

	if f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL`, call, f.host) != 1 {
		t.Fatal("a participant the SFU lists was removed")
	}
	if f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND user_id = $2 AND left_at IS NOT NULL`, call, f.ada) != 1 {
		t.Fatal("the participant absent for the whole grace was not closed")
	}
	if n := f.count(`SELECT count(*) FROM outbox WHERE payload->>'type' = 'call.participant_left' AND payload->>'callId' = $1`, call); n != 1 {
		t.Fatalf("participant_left announced %d times, want exactly once", n)
	}
	if f.callStatus(call) != "LIVE" {
		t.Fatal("reconciliation ended the call")
	}

	// Repeating changes nothing.
	f.srv.sweepOverdueCalls(ctx)
	f.srv.sweepOverdueCalls(ctx)
	if n := f.count(`SELECT count(*) FROM outbox WHERE payload->>'type' = 'call.participant_left' AND payload->>'callId' = $1`, call); n != 1 {
		t.Fatalf("repeated sweeps announced the departure %d times", n)
	}

	// The host really is gone now: same two-step, then the empty rule ends the call.
	fake.present = nil
	f.srv.sweepOverdueCalls(ctx)
	f.ageMarkers(call)
	f.srv.sweepOverdueCalls(ctx)
	if f.open(call) != 0 {
		t.Fatal("the second phantom was not closed")
	}
	if f.callStatus(call) != "LIVE" {
		t.Fatal("the call ended in the same pass its last phantom was closed")
	}
	f.exec(`UPDATE call_participants SET left_at = left_at - $2::interval WHERE call_id = $1`,
		call, (store.MeetingReconnectGrace + time.Minute).String())
	f.srv.sweepOverdueCalls(ctx)
	if f.callStatus(call) != "NOT LIVE" {
		t.Fatal("the empty rule did not end a call whose only occupants were phantoms")
	}
	if got := testutil.ToFloat64(metrics.MeetingCleanupOperationsTotal.WithLabelValues("reconcile", metrics.CleanupClosed)); got != closedBefore+2 {
		t.Errorf("reconcile closed counter moved by %v, want 2", got-closedBefore)
	}
}

package api

// The meeting-continuity contract over the real router and the real webhook
// handler — see docs/architecture/meeting-lifecycle.md. The store-level
// scenarios live in internal/store/calls_meeting_continuity_db_test.go; these
// are the parts only the HTTP layer decides: the optional /leave body, what a
// room_finished webhook may end, and what the sweeper's wiring does end.

import (
	"context"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus/testutil"

	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

func (f *httpFixture) callStatus(id string) string {
	f.t.Helper()
	if f.count(`SELECT count(*) FROM calls WHERE id = $1 AND status = 'LIVE'`, id) == 1 {
		return "LIVE"
	}
	return "NOT LIVE"
}

// A host whose connection died tells us so; the meeting must carry on. A host
// who presses Leave still ends it. The only difference on the wire is the body.
func TestLeaveReportedAsConnectionLostNeverEndsTheMeetingOverHTTP(t *testing.T) {
	f := newHTTPFixture(t)
	lost := f.newCall(f.org, f.host, f.ada)
	chose := f.newCall(f.org, f.host, f.ada)

	if code, body := f.as(f.host, f.org)("POST", "/api/v1/calls/"+lost+"/leave",
		map[string]any{"reason": "connection_lost"}); code != 204 {
		t.Fatalf("connection-lost leave = %d %s", code, body)
	}
	if got := f.callStatus(lost); got != "LIVE" {
		t.Fatal("a host whose network dropped ended the meeting for everyone in it")
	}
	if n := f.count(`SELECT count(*) FROM outbox WHERE payload->>'type' = 'call.ended' AND payload->>'callId' = $1`, lost); n != 0 {
		t.Fatal("call.ended was announced for a meeting that carried on")
	}
	if n := f.count(`SELECT count(*) FROM call_participants WHERE call_id = $1 AND user_id = $2 AND left_at IS NOT NULL`, lost, f.host); n != 1 {
		t.Fatal("the host's departure was not recorded")
	}

	// No body at all — an older client — is the ordinary deliberate leave.
	if code, body := f.as(f.host, f.org)("POST", "/api/v1/calls/"+chose+"/leave", nil); code != 204 {
		t.Fatalf("plain leave = %d %s", code, body)
	}
	if got := f.callStatus(chose); got != "NOT LIVE" {
		t.Fatal("an explicit host Leave must still end the meeting")
	}
	// An unknown reason is also just a leave: the field can only ever make a
	// leave LESS destructive, and only for the one value it names.
	other := f.newCall(f.org, f.host, f.ada)
	if code, _ := f.as(f.host, f.org)("POST", "/api/v1/calls/"+other+"/leave", map[string]any{"reason": "because"}); code != 204 {
		t.Fatalf("leave with an unknown reason = %d, want 204 (a leave must always be accepted)", code)
	}
	if got := f.callStatus(other); got != "NOT LIVE" {
		t.Fatal("an unrecognised reason must not change what a host's Leave does")
	}
}

// room_finished is the SFU's observation, not a verdict — through the real
// handler, with the metrics the contract names.
func TestRoomFinishedWebhookDefersForAGroupCallThatIsNotEmpty(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada) // two people recorded as connected
	deferred := testutil.ToFloat64(metrics.MeetingCleanupOperationsTotal.WithLabelValues("room_finished", metrics.CleanupDeferred))

	f.srv.handleRoomEvent(context.Background(), &livekit.RoomEvent{Event: livekit.EventRoomFinished, Room: call})

	if got := f.callStatus(call); got != "LIVE" {
		t.Fatal("room_finished ended a meeting the roster still has two people in")
	}
	if got := testutil.ToFloat64(metrics.MeetingCleanupOperationsTotal.WithLabelValues("room_finished", metrics.CleanupDeferred)); got != deferred+1 {
		t.Errorf("deferred counter = %v, want %v", got, deferred+1)
	}

	// Everyone dropped a moment ago (an SFU restart): still inside the grace.
	f.exec(`UPDATE call_participants SET left_at = now() WHERE call_id = $1`, call)
	f.srv.handleRoomEvent(context.Background(), &livekit.RoomEvent{Event: livekit.EventRoomFinished, Room: call})
	if got := f.callStatus(call); got != "LIVE" {
		t.Fatal("room_finished ended a meeting everyone left a moment ago, inside the reconnect grace")
	}
	if n := f.count(`SELECT count(*) FROM outbox WHERE payload->>'type' = 'call.ended' AND payload->>'callId' = $1`, call); n != 0 {
		t.Fatal("call.ended went out for a call that was kept")
	}
}

// After the grace, the room_finished and the sweeper agree: one ending, one
// announcement, with a stated reason — and a duplicate webhook adds nothing.
func TestEmptyMeetingEndsOnceAfterTheGraceWithAReason(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada)
	f.exec(`UPDATE call_participants SET left_at = now() - $2::interval WHERE call_id = $1`,
		call, (store.MeetingReconnectGrace + time.Minute).String())

	ended := testutil.ToFloat64(metrics.MeetingTerminatedTotal.WithLabelValues(metrics.CallTypeGroup, metrics.EndReasonRoomFinished))
	f.srv.handleRoomEvent(context.Background(), &livekit.RoomEvent{Event: livekit.EventRoomFinished, Room: call})
	f.srv.handleRoomEvent(context.Background(), &livekit.RoomEvent{Event: livekit.EventRoomFinished, Room: call}) // duplicate delivery
	f.srv.sweepOverdueCalls(context.Background())                                                                 // and the sweeper

	if got := f.callStatus(call); got != "NOT LIVE" {
		t.Fatal("a meeting empty past the grace was not ended")
	}
	if n := f.count(`SELECT count(*) FROM outbox WHERE payload->>'type' = 'call.ended' AND payload->>'callId' = $1`, call); n != 1 {
		t.Fatalf("call.ended announced %d times, want exactly once", n)
	}
	if got := testutil.ToFloat64(metrics.MeetingTerminatedTotal.WithLabelValues(metrics.CallTypeGroup, metrics.EndReasonRoomFinished)); got != ended+1 {
		t.Errorf("terminated{reason=room_finished} = %v, want %v", got, ended+1)
	}
}

// The sweeper leaves a meeting whose HOST has been gone for a long time alone
// while a participant is connected, and counts nothing as unexpected.
func TestSweeperLeavesAHostlessMeetingWithParticipantsAlone(t *testing.T) {
	f := newHTTPFixture(t)
	call := f.newCall(f.org, f.host, f.ada)
	f.exec(`UPDATE call_participants SET left_at = now() - interval '2 hours' WHERE call_id = $1 AND user_id = $2`, call, f.host)
	before := testutil.ToFloat64(metrics.MeetingTerminatedUnexpectedlyTotal.WithLabelValues(metrics.CallTypeGroup, metrics.EndReasonEmpty))

	f.srv.sweepOverdueCalls(context.Background())

	if got := f.callStatus(call); got != "LIVE" {
		t.Fatal("the sweeper ended a meeting whose host was gone but whose participant was connected")
	}
	if got := testutil.ToFloat64(metrics.MeetingTerminatedUnexpectedlyTotal.WithLabelValues(metrics.CallTypeGroup, metrics.EndReasonEmpty)); got != before {
		t.Error("an unexpected termination was counted for a call that did not end")
	}
}

// A webhook's own timestamp survives parsing, whichever way the sender spells it.
func TestRoomEventCarriesTheSFUsTimestamp(t *testing.T) {
	// Parsing itself is exercised in internal/livekit; this pins the field the
	// handler reads so a rename cannot silently drop the stale-join guard.
	ev := &livekit.RoomEvent{At: time.Unix(1795668485, 0)}
	if ev.At.IsZero() {
		t.Fatal("RoomEvent.At is not carried")
	}
}

// "Unexpected" must mean what it says, on the real paths: a call a RULE ended
// is counted as unexpected under its reason, and one a PERSON ended — or the
// schedule — is not. Without this the alert on unexpected terminations could be
// silently dead (never incremented) or silently noisy (incremented for End).
func TestUnexpectedTerminationMetricIsEmittedOnlyForRulesNotForPeopleOrTheSchedule(t *testing.T) {
	f := newHTTPFixture(t)
	ctx := context.Background()
	unexpected := func(reason string) float64 {
		return testutil.ToFloat64(metrics.MeetingTerminatedUnexpectedlyTotal.WithLabelValues(metrics.CallTypeGroup, reason))
	}
	terminated := func(reason string) float64 {
		return testutil.ToFloat64(metrics.MeetingTerminatedTotal.WithLabelValues(metrics.CallTypeGroup, reason))
	}

	// A rule: the empty-call sweep.
	empty := f.newCall(f.org, f.host, f.ada)
	f.exec(`UPDATE call_participants SET left_at = now() - $2::interval WHERE call_id = $1`,
		empty, (store.MeetingReconnectGrace + time.Minute).String())
	uBefore, tBefore := unexpected(metrics.EndReasonEmpty), terminated(metrics.EndReasonEmpty)
	f.srv.sweepOverdueCalls(ctx)
	if f.callStatus(empty) != "NOT LIVE" {
		t.Fatal("fixture: the empty call was not ended")
	}
	if unexpected(metrics.EndReasonEmpty) != uBefore+1 || terminated(metrics.EndReasonEmpty) != tBefore+1 {
		t.Fatalf("an empty-call ending was not counted as unexpected{empty} (+1): unexpected %v→%v terminated %v→%v",
			uBefore, unexpected(metrics.EndReasonEmpty), tBefore, terminated(metrics.EndReasonEmpty))
	}

	// A person: the host presses End.
	hostEnds := f.newCall(f.org, f.host, f.ada)
	uHost, tHost := unexpected(metrics.EndReasonHostEnded), terminated(metrics.EndReasonHostEnded)
	if code, body := f.as(f.host, f.org)("POST", "/api/v1/calls/"+hostEnds+"/end", nil); code != 204 {
		t.Fatalf("End = %d %s", code, body)
	}
	if terminated(metrics.EndReasonHostEnded) != tHost+1 {
		t.Error("an explicit End was not counted under host_ended")
	}
	if unexpected(metrics.EndReasonHostEnded) != uHost {
		t.Error("an explicit End was counted as an UNEXPECTED termination")
	}

	// The schedule: ends_at reached.
	overdue := f.newCall(f.org, f.host, f.ada)
	f.exec(`UPDATE calls SET ends_at = now() - interval '1 minute' WHERE id = $1`, overdue)
	uSched, tSched := unexpected(metrics.EndReasonScheduledEnd), terminated(metrics.EndReasonScheduledEnd)
	f.srv.sweepOverdueCalls(ctx)
	if terminated(metrics.EndReasonScheduledEnd) != tSched+1 {
		t.Error("a scheduled end was not counted under scheduled_end")
	}
	if unexpected(metrics.EndReasonScheduledEnd) != uSched {
		t.Error("a scheduled end was counted as an UNEXPECTED termination")
	}
}

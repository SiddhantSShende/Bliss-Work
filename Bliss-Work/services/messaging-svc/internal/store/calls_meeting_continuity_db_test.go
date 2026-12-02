package store

// The meeting-continuity contract: a meeting people are in must not end because
// of a temporary disconnect, a token refresh, a webhook arriving late or twice,
// or two replicas sweeping at once — and must end exactly once when it really is
// over.
//
// These are the Go half of docs/architecture/meeting-lifecycle.md's scenario
// table. The Rust service has no Postgres-backed equivalent yet (see the doc's
// "Gap" note); scripts/check-meeting-lifecycle-contract.py is what keeps the two
// implementations' constants, reasons and metric names from drifting apart.
//
// Real Postgres with RLS enforcing, opt-in via MESSAGING_TEST_DATABASE_URL — see
// calls_lifecycle_db_test.go's header.

import (
	"bufio"
	"context"
	"encoding/json"
	"os"
	"strconv"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

// A meeting that is "extended in time" is a meeting every sweep leaves alone.
// The two rules that could touch a meeting with people in it are run with the
// grace collapsed to nothing, which is the strictest thing they can be asked.
func sweepEverything(t *testing.T, s *Store) []*CallDTO {
	t.Helper()
	ctx := context.Background()
	var all []*CallDTO
	for _, run := range []func() ([]*CallDTO, error){
		func() ([]*CallDTO, error) { return s.ExpireOverdueCalls(ctx, OverdueSweepLimit) },
		func() ([]*CallDTO, error) { return s.ExpireHostlessCalls(ctx, time.Nanosecond, OverdueSweepLimit) },
		func() ([]*CallDTO, error) { return s.ExpireEmptyCalls(ctx, time.Nanosecond, OverdueSweepLimit) },
		func() ([]*CallDTO, error) { return s.ExpireAbandonedCalls(ctx, AbandonedCallAfter, OverdueSweepLimit) },
	} {
		ended, err := run()
		if err != nil {
			t.Fatalf("sweep: %v", err)
		}
		all = append(all, ended...)
	}
	return all
}

func requireLive(t *testing.T, s *Store, id, why string) {
	t.Helper()
	if got := callStatus(t, s, id); got != CallLive {
		t.Fatalf("%s: call status = %q, want LIVE", why, got)
	}
}

// 1 — the meeting stays up for as long as people are connected.
func TestMeetingContinuity_StaysActiveWhileParticipantsAreConnected(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, ahead(3*time.Hour)) // joined two hours ago, 3 h to its scheduled end
	for i := 0; i < 5; i++ {
		if ended := sweepEverything(t, s); endedContains(ended, c.id) {
			t.Fatalf("sweep %d ended a meeting two people are connected to", i)
		}
	}
	requireLive(t, s, c.id, "after repeated sweeps")
	if n := openParticipants(t, s, c.id); n != 2 {
		t.Fatalf("%d open rows, want 2", n)
	}
}

// 2, 3 — one participant drops and reconnects inside the grace.
func TestMeetingContinuity_ParticipantReconnectsWithinGrace(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, ""); err != nil {
		t.Fatal(err)
	}
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("the meeting ended while its host was still connected")
	}
	if err := s.MarkJoined(ctx, c.orgID, c.guest, c.id); err != nil { // token request: the way back in
		t.Fatal(err)
	}
	if n := openParticipants(t, s, c.id); n != 2 {
		t.Fatalf("%d open rows after the reconnect, want 2", n)
	}
	requireLive(t, s, c.id, "after the participant came back")
}

// 4, 5 — the host drops (the meeting goes on) and comes back (and is host again).
func TestMeetingContinuity_HostDropsAndReconnects(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, ""); err != nil {
		t.Fatal(err)
	}
	backdateDeparture(t, s, c.id, time.Hour)
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("a meeting with a connected participant ended because its host was gone")
	}
	if err := s.MarkJoined(ctx, c.orgID, c.host, c.id); err != nil {
		t.Fatal(err)
	}
	row := getParticipantRow(t, s, c.id, c.host)
	if row.leftAt != nil {
		t.Fatal("the host's seat was not restored when they came back")
	}
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("the meeting ended after the host returned")
	}
}

// 6 — the connection drops unexpectedly and the client says so: no ending, ever,
// even though the person who lost their connection is the host.
func TestMeetingContinuity_ConnectionLostLeaveNeverEndsTheMeeting(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	recorded, _, ended, err := s.LeaveCallConnectionLost(ctx, c.orgID, c.host, c.id)
	if err != nil {
		t.Fatal(err)
	}
	if ended != nil {
		t.Fatal("a host whose network dropped ended the meeting for everyone")
	}
	if !recorded {
		t.Error("the departure was not recorded")
	}
	requireLive(t, s, c.id, "after the host's connection was lost")

	// The same host pressing Leave on purpose is still the explicit end.
	c2 := seedLiveCall(t, s, nil)
	_, _, ended, err = s.LeaveCall(ctx, c2.orgID, c2.host, c2.id)
	if err != nil || ended == nil {
		t.Fatalf("an explicit host Leave must still end the meeting (ended=%v err=%v)", ended != nil, err)
	}
}

// 7 — a delayed heartbeat is the SFU's own keepalive being slow: nothing here
// may act on the webhook's lateness. A departure delivered long after it
// happened, followed by the reconnect's join carrying an EARLIER event time,
// must not strand the participant as gone.
func TestMeetingContinuity_DelayedWebhookDoesNotStrandAParticipant(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	if err := s.MarkJoinedFromSFU(ctx, c.id, c.host, "PA_1"); err != nil {
		t.Fatal(err)
	}
	// The old session's departure arrives (late) ...
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, "PA_1"); err != nil {
		t.Fatal(err)
	}
	// ... and the new session's join, which the SFU stamped 2 seconds BEFORE we
	// recorded that departure, arrives after it.
	restored, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, "PA_2", time.Now().Add(-2*time.Second))
	if err != nil {
		t.Fatal(err)
	}
	if !restored {
		t.Fatal("a reconnect delivered after its predecessor's departure left the participant marked as gone")
	}
	if row := getParticipantRow(t, s, c.id, c.host); row.leftAt != nil {
		t.Fatal("left_at is still set for a connected participant")
	}
}

// The root cause, as the client produces it: the scheduled token refresh. Token
// request first (MarkJoined, which clears left_at), then the deliberate
// disconnect (participant_left for the old session), then the reconnect
// (participant_joined for a new one). The host must be present at the end.
func TestMeetingContinuity_TokenRefreshReconnectKeepsTheHostPresent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	// Make the guest leave for real so that the host's row is the only thing
	// keeping the meeting from being empty: this is the shape in which losing the
	// host's presence ended the meeting.
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, ""); err != nil {
		t.Fatal(err)
	}

	if err := s.MarkJoinedFromSFU(ctx, c.id, c.host, "PA_before"); err != nil {
		t.Fatal(err)
	}
	if err := s.MarkJoined(ctx, c.orgID, c.host, c.id); err != nil { // callToken(REFRESH)
		t.Fatal(err)
	}
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, "PA_before"); err != nil { // room.disconnect()
		t.Fatal(err)
	}
	if row := getParticipantRow(t, s, c.id, c.host); row.leftAt == nil {
		t.Fatal("fixture: the old session's departure should have closed the row — this is the bug's precondition")
	}
	if _, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, "PA_after", time.Now()); err != nil { // room.connect()
		t.Fatal(err)
	}

	if row := getParticipantRow(t, s, c.id, c.host); row.leftAt != nil {
		t.Fatal("after a token refresh the host is still recorded as having left, though they are connected: " +
			"the hostless/empty sweeps would end the meeting under them")
	}
	backdateDeparture(t, s, c.id, time.Hour)
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("the meeting was ended around a host who had just refreshed their token")
	}
	requireLive(t, s, c.id, "after the token refresh")
}

// Go twin of the Rust test `a_token_refresh_departure_and_join_racing_in_any_order_...`.
// A token refresh makes the SFU emit a departure for the OLD session and a join for the NEW one, and the two can
// arrive in either order or at the same moment:
//
//	departure first: it closes the row (its session is still current), then the join re-opens it and records the new session;
//	join first:      the new session replaces the old, and the old session's later departure is ignored as stale.
//
// Either way the host must end present, on the new session, and the meeting must still be live. Repeated so both
// orders occur.
func TestMeetingContinuity_RefreshDepartureAndJoinRacingInAnyOrderLeaveTheHostPresent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	for round := 0; round < 12; round++ {
		c := seedLiveCall(t, s, nil)
		if err := s.MarkJoinedFromSFU(ctx, c.id, c.host, "PA_old"); err != nil {
			t.Fatal(err)
		}
		if err := s.MarkJoined(ctx, c.orgID, c.host, c.id); err != nil { // callToken(REFRESH): clears left_at first
			t.Fatal(err)
		}
		var wg sync.WaitGroup
		errs := make(chan error, 2)
		wg.Add(2)
		go func() {
			defer wg.Done()
			_, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, "PA_old")
			errs <- err
		}()
		go func() {
			defer wg.Done()
			_, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, "PA_new", time.Now())
			errs <- err
		}()
		wg.Wait()
		close(errs)
		for err := range errs {
			if err != nil {
				t.Fatalf("round %d: %v", round, err)
			}
		}
		if row := getParticipantRow(t, s, c.id, c.host); row.leftAt != nil {
			t.Fatalf("round %d: the refreshed host was left closed by the race", round)
		}
		var sid *string
		if err := s.withBypass(ctx, func(tx pgx.Tx) error {
			return tx.QueryRow(ctx, `SELECT session_id FROM call_participants WHERE call_id = $1 AND user_id = $2`, c.id, c.host).Scan(&sid)
		}); err != nil {
			t.Fatal(err)
		}
		if sid == nil || *sid != "PA_new" {
			t.Fatalf("round %d: the new session was not the one recorded: %v", round, sid)
		}
		requireLive(t, s, c.id, "after the racing refresh departure and join")
	}
}

// A join event that is STALE — its connection has demonstrably ended before the
// departure we recorded — must not revive a participant who is not there.
func TestMeetingContinuity_StaleJoinDoesNotResurrectAParticipant(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	if err := s.MarkJoinedFromSFU(ctx, c.id, c.guest, "PA_old"); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, "PA_old"); err != nil {
		t.Fatal(err)
	}
	restored, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.guest, "PA_ghost", time.Now().Add(-time.Hour))
	if err != nil {
		t.Fatal(err)
	}
	if restored {
		t.Fatal("a join stamped an hour before the recorded departure revived the participant")
	}
	if row := getParticipantRow(t, s, c.id, c.guest); row.leftAt == nil {
		t.Fatal("left_at was cleared by a stale join")
	}
}

// 14 (duplicate events) — at-least-once delivery: the same join twice is one
// connection, the same departure twice is one departure.
func TestMeetingContinuity_DuplicateWebhooksAreIdempotent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	if _, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.guest, "PA_1", time.Now()); err != nil {
		t.Fatal(err)
	}
	first, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, "PA_1")
	if err != nil || !first {
		t.Fatalf("first departure: recorded=%v err=%v", first, err)
	}
	// A duplicate delivery of the SAME join must not bring them back.
	restored, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.guest, "PA_1", time.Now())
	if err != nil || restored {
		t.Fatalf("a duplicate join restored presence (restored=%v err=%v)", restored, err)
	}
	second, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, "PA_1")
	if err != nil || second {
		t.Fatalf("a duplicate departure was reported as new (recorded=%v err=%v)", second, err)
	}
}

// 10 — two participants disconnect at the same instant; the meeting is neither
// ended by either of them nor miscounted.
func TestMeetingContinuity_SimultaneousDisconnectsAreCountedExactly(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)

	var wg sync.WaitGroup
	var recorded atomic.Int32
	for _, u := range []string{c.host, c.guest} {
		wg.Add(1)
		go func(u string) {
			defer wg.Done()
			ok, _, err := s.MarkLeftFromSFU(ctx, c.id, u, "")
			if err != nil {
				t.Errorf("MarkLeftFromSFU(%s): %v", u, err)
				return
			}
			if ok {
				recorded.Add(1)
			}
		}(u)
	}
	wg.Wait()
	if n := recorded.Load(); n != 2 {
		t.Fatalf("%d departures recorded, want 2", n)
	}
	if n := openParticipants(t, s, c.id); n != 0 {
		t.Fatalf("%d rows still open", n)
	}
	requireLive(t, s, c.id, "straight after both dropped (grace not elapsed)")
	if ended, err := s.ExpireEmptyCalls(ctx, MeetingReconnectGrace, OverdueSweepLimit); err != nil || endedContains(ended, c.id) {
		t.Fatalf("a freshly-emptied meeting ended inside the grace (err=%v)", err)
	}
}

// 11 — the last participant leaves on purpose: the meeting is over only after
// the grace, not at the click.
func TestMeetingContinuity_LastParticipantLeavingDoesNotEndItImmediately(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, ""); err != nil {
		t.Fatal(err)
	}
	_, _, ended, err := s.LeaveCall(ctx, c.orgID, c.guest, c.id) // a PARTICIPANT's leave
	if err != nil {
		t.Fatal(err)
	}
	if ended != nil {
		t.Fatal("a participant's leave ended the meeting synchronously")
	}
	requireLive(t, s, c.id, "right after the last participant left")
	backdateDeparture(t, s, c.id, MeetingReconnectGrace+time.Second)
	got, err := s.ExpireEmptyCalls(ctx, MeetingReconnectGrace, OverdueSweepLimit)
	if err != nil || !endedContains(got, c.id) {
		t.Fatalf("an empty meeting was not expired after the grace (err=%v)", err)
	}
}

// 13, 14 — explicit host termination, and a duplicate of it.
func TestMeetingContinuity_ExplicitEndIsIdempotent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, ahead(time.Hour))

	first, err := s.EndCall(ctx, c.orgID, c.host, c.id)
	if err != nil || first == nil {
		t.Fatalf("host End: call=%v err=%v", first != nil, err)
	}
	second, err := s.EndCall(ctx, c.orgID, c.host, c.id)
	if err != nil {
		t.Fatalf("duplicate End: %v", err)
	}
	if second != nil {
		t.Fatal("a duplicate End announced a second ending")
	}
	// ...and every other route to the same ending is equally quiet.
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("a sweep re-ended a call that was already ended")
	}
	if got, _, err := s.EndCallFromSFU(ctx, c.id, time.Nanosecond); err != nil || got != nil {
		t.Fatalf("room_finished after End re-ended it (ended=%v err=%v)", got != nil, err)
	}
}

// 9, 15, 17 — two replicas sweeping while a participant refreshes in a loop.
// The guest stays connected throughout; the host's row is closed and re-opened
// over and over, as a token refresh does. The meeting must never end, and the
// sweeps must never error.
func TestMeetingContinuity_ConcurrentSweepsAndRefreshesNeverEndAnActiveMeeting(t *testing.T) {
	s1 := lifecycleStore(t)
	s2 := lifecycleStore(t) // a second replica: its own pool, the same database
	ctx := context.Background()
	c := seedLiveCall(t, s1, ahead(time.Hour))

	stop := make(chan struct{})
	var wg sync.WaitGroup
	var ended atomic.Int32
	for _, st := range []*Store{s1, s2} {
		wg.Add(1)
		go func(st *Store) {
			defer wg.Done()
			for {
				select {
				case <-stop:
					return
				default:
				}
				for _, f := range []func() ([]*CallDTO, error){
					func() ([]*CallDTO, error) { return st.ExpireHostlessCalls(ctx, time.Nanosecond, OverdueSweepLimit) },
					func() ([]*CallDTO, error) { return st.ExpireEmptyCalls(ctx, time.Nanosecond, OverdueSweepLimit) },
				} {
					got, err := f()
					if err != nil {
						t.Errorf("concurrent sweep: %v", err)
						return
					}
					if endedContains(got, c.id) {
						ended.Add(1)
					}
				}
			}
		}(st)
	}
	for i := 0; i < 40; i++ {
		sid := "PA_" + time.Now().Format("150405.000000") + string(rune('a'+i%26))
		_, _, _ = s1.MarkLeftFromSFU(ctx, c.id, c.host, "")
		if _, err := s1.MarkJoinedFromSFUAt(ctx, c.id, c.host, sid, time.Now()); err != nil {
			t.Errorf("refresh %d: %v", i, err)
		}
	}
	close(stop)
	wg.Wait()

	if n := ended.Load(); n != 0 {
		t.Fatalf("a sweep ended the meeting %d time(s) while a participant stayed connected", n)
	}
	requireLive(t, s1, c.id, "after concurrent sweeps and refreshes")
}

// 17 — two replicas both find the same empty meeting: exactly one ends it.
func TestMeetingContinuity_TwoReplicasEndAnEmptyMeetingExactlyOnce(t *testing.T) {
	s1 := lifecycleStore(t)
	s2 := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s1, nil)
	for _, u := range []string{c.host, c.guest} {
		if _, _, err := s1.MarkLeftFromSFU(ctx, c.id, u, ""); err != nil {
			t.Fatal(err)
		}
	}
	backdateDeparture(t, s1, c.id, time.Hour)

	var wg sync.WaitGroup
	var winners atomic.Int32
	for _, st := range []*Store{s1, s2} {
		wg.Add(1)
		go func(st *Store) {
			defer wg.Done()
			got, err := st.ExpireEmptyCalls(ctx, MeetingReconnectGrace, OverdueSweepLimit)
			if err != nil {
				t.Errorf("sweep: %v", err)
				return
			}
			if endedContains(got, c.id) {
				winners.Add(1)
			}
		}(st)
	}
	wg.Wait()
	if n := winners.Load(); n != 1 {
		t.Fatalf("%d replicas announced ending the same call, want exactly 1", n)
	}
}

// 16 — a service restart in the middle of a meeting loses nothing: the whole
// of the lifecycle lives in Postgres, so a brand-new Store over the same
// database sees the same call and leaves it alone.
func TestMeetingContinuity_RestartMidMeetingLeavesItLive(t *testing.T) {
	s1 := lifecycleStore(t)
	c := seedLiveCall(t, s1, ahead(time.Hour))
	s1.Close() // the old process is gone
	s2 := lifecycleStore(t)
	if ended := sweepEverything(t, s2); endedContains(ended, c.id) {
		t.Fatal("a freshly-started replica ended a meeting that was in progress")
	}
	requireLive(t, s2, c.id, "after a restart")
	if n := openParticipants(t, s2, c.id); n != 2 {
		t.Fatalf("%d open rows after a restart, want 2", n)
	}
}

// 12 (SFU side) — room_finished is the SFU's observation, not a verdict.
func TestMeetingContinuity_RoomFinishedDefersWhilePeopleAreOrWereJustThere(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()

	// Somebody is still recorded as connected: the roster wins.
	present := seedLiveCall(t, s, nil)
	got, outcome, err := s.EndCallFromSFU(ctx, present.id, MeetingReconnectGrace)
	if err != nil {
		t.Fatal(err)
	}
	if got != nil || outcome != RoomFinishedPresent {
		t.Fatalf("room_finished with people on the roster: ended=%v outcome=%q", got != nil, outcome)
	}
	requireLive(t, s, present.id, "room_finished with people on the roster")

	// Everyone dropped a moment ago — every connection died at once (an SFU
	// restart, an edge blip). The room is gone; the meeting must survive it.
	blip := seedLiveCall(t, s, nil)
	for _, u := range []string{blip.host, blip.guest} {
		if _, _, err := s.MarkLeftFromSFU(ctx, blip.id, u, ""); err != nil {
			t.Fatal(err)
		}
	}
	got, outcome, err = s.EndCallFromSFU(ctx, blip.id, MeetingReconnectGrace)
	if err != nil {
		t.Fatal(err)
	}
	if got != nil || outcome != RoomFinishedInGrace {
		t.Fatalf("room_finished straight after everyone dropped: ended=%v outcome=%q", got != nil, outcome)
	}
	requireLive(t, s, blip.id, "room_finished inside the grace")

	// ...and a participant who reconnects afterwards finds it still there.
	if err := s.MarkJoined(ctx, blip.orgID, blip.host, blip.id); err != nil {
		t.Fatalf("rejoin after room_finished: %v", err)
	}
	if n := openParticipants(t, s, blip.id); n != 1 {
		t.Fatalf("%d open rows after the rejoin, want 1", n)
	}
}

// 19 — the maximum duration (the call's scheduled end) still ends a meeting
// with people in it. That is a product policy this change leaves alone.
func TestMeetingContinuity_ScheduledEndStillEndsAMeetingPeopleAreIn(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, ago(time.Minute))
	ended, err := s.ExpireOverdueCalls(context.Background(), OverdueSweepLimit)
	if err != nil || !endedContains(ended, c.id) {
		t.Fatalf("a meeting past its scheduled end was not ended (err=%v)", err)
	}
}

// 20 — the database is the authority. There is no cache of presence to go
// stale: with the SFU's webhook lost entirely (no departure ever recorded), a
// connected-looking participant keeps the meeting alive until the clock rules —
// not until some other store's idea of the room says otherwise.
func TestMeetingContinuity_RosterInTheDatabaseIsTheOnlyAuthority(t *testing.T) {
	s := lifecycleStore(t)
	c := seedLiveCall(t, s, nil)
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("a call with connected participants on the roster ended without any signal that they left")
	}
}

// Replays the REAL webhook sequence of a client token refresh (captured from livekit-server v1.13.5,
// internal/livekit/testdata) through the actual store functions: the host's token request, the old
// session's departure, then the new session's join — each with the SFU's own sid and createdAt.
func TestMeetingContinuity_RealRefreshSequenceLeavesTheHostPresent(t *testing.T) {
	s := lifecycleStore(t)
	ctx := context.Background()
	c := seedLiveCall(t, s, nil)
	if _, _, err := s.MarkLeftFromSFU(ctx, c.id, c.guest, ""); err != nil { // the host alone keeps it from being empty
		t.Fatal(err)
	}

	f, err := os.Open("../livekit/testdata/real_webhooks.jsonl")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	type ev struct {
		Event       string `json:"event"`
		CreatedAt   string `json:"createdAt"`
		Participant struct {
			Identity string `json:"identity"`
			SID      string `json:"sid"`
		} `json:"participant"`
	}
	var host []ev
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 1<<20), 1<<20)
	for sc.Scan() {
		var e ev
		if err := json.Unmarshal(sc.Bytes(), &e); err != nil {
			t.Fatal(err)
		}
		if e.Participant.Identity == "host" {
			host = append(host, e)
		}
	}
	// host: joined(sid1), left(sid1), joined(sid2), left(sid2)
	if len(host) < 3 || host[0].Event != "participant_joined" || host[1].Event != "participant_left" || host[2].Event != "participant_joined" {
		t.Fatalf("fixture shape changed: %+v", host)
	}
	at := func(e ev) time.Time {
		secs, _ := strconv.ParseInt(e.CreatedAt, 10, 64)
		return time.Unix(secs, 0)
	}

	if _, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, host[0].Participant.SID, at(host[0])); err != nil {
		t.Fatal(err)
	}
	if err := s.MarkJoined(ctx, c.orgID, c.host, c.id); err != nil { // callToken(REFRESH), before room.disconnect()
		t.Fatal(err)
	}
	if recorded, _, err := s.MarkLeftFromSFU(ctx, c.id, c.host, host[1].Participant.SID); err != nil || !recorded {
		t.Fatalf("the old session's departure must close the row (the bug's precondition): recorded=%v err=%v", recorded, err)
	}
	// The real join is stamped a second after the real departure; our receipt of the departure is "now",
	// which in this replay is long after both stamps — the exact shape a slow webhook delivery takes.
	// The skew guard must still tell it from a stale echo, because the join is NOT older than the departure.
	restored, err := s.MarkJoinedFromSFUAt(ctx, c.id, c.host, host[2].Participant.SID, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	if !restored || getParticipantRow(t, s, c.id, c.host).leftAt != nil {
		t.Fatal("replaying the real refresh sequence left the host recorded as gone")
	}
	backdateDeparture(t, s, c.id, 24*time.Hour)
	if ended := sweepEverything(t, s); endedContains(ended, c.id) {
		t.Fatal("the meeting ended around a host who had refreshed — the original defect")
	}
}

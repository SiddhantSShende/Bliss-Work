package server

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/hydrate"
	"github.com/task-board/ws-gateway/internal/store"
)

// The replay protocol: a hello ends in replay.done or — for a client that said it
// understands it — an explicit replay.failed. These run real sockets against the
// real handler and a real Redis (skipped when unreachable); the dependency
// failures are injected, not mocked away.

var capable = []string{"replay.failed"}

func hello(caps []string, seq *int64) map[string]any {
	m := map[string]any{"type": "hello"}
	if caps != nil {
		m["caps"] = caps
	}
	if seq != nil {
		m["lastSeenSeq"] = *seq
	}
	return m
}

func i64(v int64) *int64 { return &v }

// readUntilAny reads frames until one of the given types arrives and returns all
// frames read, ending with it.
func readUntilAny(t *testing.T, ctx context.Context, c *websocket.Conn, types ...string) []map[string]any {
	t.Helper()
	var frames []map[string]any
	for {
		_, data, err := c.Read(ctx)
		if err != nil {
			t.Fatalf("read (waiting for %v, got %v): %v", types, frames, err)
		}
		var f map[string]any
		if json.Unmarshal(data, &f) != nil {
			continue
		}
		frames = append(frames, f)
		for _, want := range types {
			if f["type"] == want {
				return frames
			}
		}
	}
}

// closedStore is a Redis client that fails every call immediately and
// deterministically.
func closedStore(t *testing.T) *store.Store {
	t.Helper()
	st, err := store.New(testRedisURL())
	if err != nil {
		t.Fatal(err)
	}
	_ = st.Close()
	return st
}

func seedEvents(t *testing.T, st *store.Store, user string, n int) []string {
	t.Helper()
	var ids []string
	base := time.Now().UnixMilli()
	for i := 0; i < n; i++ {
		id := uuid.NewString()
		ids = append(ids, id)
		raw := fmt.Sprintf(`{"type":"task.assigned","eventId":%q,"occurredAt":"2026-10-07T09:00:00Z"}`, id)
		if err := st.AppendOutbox(context.Background(), user, base+int64(i), []byte(raw)); err != nil {
			t.Fatal(err)
		}
	}
	return ids
}

func eventFrames(frames []map[string]any) []map[string]any {
	var out []map[string]any
	for _, f := range frames {
		switch f["type"] {
		case "ready", "replay.done", "replay.failed", "presence.snapshot", "pong":
		default:
			out = append(out, f)
		}
	}
	return out
}

func dialUser(t *testing.T, ts *testServer, ctx context.Context, user string) *websocket.Conn {
	t.Helper()
	return ts.dial(t, ctx, ts.auth.mint(t, user, uuid.NewString(), uuid.NewString(), time.Minute))
}

func TestReplay_Success_EndsInDoneAndNeverFailed(t *testing.T) {
	ts := newTestServer(t, context.Background())
	user := uuid.NewString()
	ids := seedEvents(t, ts.srv.store, user, 3)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := dialUser(t, ts, ctx, user)
	defer c.CloseNow()

	send(t, ctx, c, hello(capable, nil))
	frames := readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	if last := frames[len(frames)-1]; last["type"] != "replay.done" {
		t.Fatalf("ended in %v, want replay.done", last)
	}
	if got := eventFrames(frames); len(got) != len(ids) {
		t.Fatalf("delivered %d events, want %d", len(got), len(ids))
	}
}

func TestReplay_RedisFailure_CapableClientIsToldExplicitly_AndTheSocketSurvives(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ts.srv.store = closedStore(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := dialUser(t, ts, ctx, uuid.NewString())
	defer c.CloseNow()

	send(t, ctx, c, hello(capable, nil))
	frames := readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	f := frames[len(frames)-1]
	if f["type"] != "replay.failed" {
		t.Fatalf("a failed replay ended in %v; it must never look successful", f)
	}
	if f["reason"] != replayUnavailable || f["retryable"] != true {
		t.Fatalf("frame = %v, want a retryable 'unavailable'", f)
	}
	if after, _ := f["retryAfterMs"].(float64); after < 1000 || after > 15_000 {
		t.Fatalf("retryAfterMs = %v, want a bounded, jittered wait", f["retryAfterMs"])
	}
	if len(eventFrames(frames)) != 0 {
		t.Fatalf("a failed replay delivered events: %v", frames)
	}
	// Nothing internal in the frame: only the contract's keys.
	for k := range f {
		switch k {
		case "type", "reason", "retryable", "retryAfterMs":
		default:
			t.Fatalf("replay.failed carries unexpected field %q", k)
		}
	}
	// The socket is not closed: live traffic and pings continue.
	send(t, ctx, c, map[string]any{"type": "ping"})
	readUntil(t, ctx, c, "pong")
}

// A client that predates replay.failed gets what it always got for a failed Redis
// read: an open socket and no replay.done. Closing it would be a regression —
// deployed clients reset their reconnect backoff on every open, so a Redis blip
// would become a fleet-wide redial loop.
func TestReplay_RedisFailure_LegacyClientIsNotBounced(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ts.srv.store = closedStore(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := dialUser(t, ts, ctx, uuid.NewString())
	defer c.CloseNow()

	send(t, ctx, c, hello(nil, nil)) // an older client: no caps
	send(t, ctx, c, map[string]any{"type": "ping"})
	frames := readUntilAny(t, ctx, c, "pong")
	if countType(frames, "replay.failed")+countType(frames, "replay.done") != 0 {
		t.Fatalf("a legacy client was sent %v", frames)
	}
	if ts.hub.Count() != 1 {
		t.Fatal("the legacy client's socket was closed")
	}
}

// A hello whose OWN deadline has expired on a healthy socket must still end in an
// explicit frame, not in silence.
func TestReplay_HelloDeadlineExpiry_StillTellsACapableClient(t *testing.T) {
	srv := &Server{store: newTestStore(t), hub: hub.New(), log: quiet()}
	claims := &auth.Claims{UserID: uuid.NewString(), OrgID: uuid.NewString(), Expiry: time.Now().Add(time.Hour)}
	conn := hub.NewConn(claims.UserID, uuid.NewString(), "")
	sess := &session{}
	sess.claims.Store(claims)
	ctx, cancel := context.WithTimeout(context.Background(), time.Nanosecond)
	defer cancel()
	time.Sleep(5 * time.Millisecond) // the deadline has passed; the connection has not closed

	srv.hello(ctx, conn, sess, &clientFrame{Type: "hello", Caps: capable})
	var last map[string]any
	for len(conn.Send) > 0 {
		_ = json.Unmarshal(<-conn.Send, &last)
	}
	if last == nil || last["type"] != "replay.failed" || last["reason"] != replayUnavailable {
		t.Fatalf("last frame = %v, want replay.failed/unavailable", last)
	}
}

func TestReplay_RedisTimeout_IsBoundedAndReported(t *testing.T) {
	shortHelloSteps(t, time.Second)
	proxy := newDelayRedisProxy(t, testRedisURL())
	st, err := store.New(proxy.url())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = st.Close() })
	ts := newTestServer(t, context.Background())
	ts.srv.store = st

	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	c := dialUser(t, ts, ctx, uuid.NewString())
	defer func() { proxy.delay.Store(0); c.CloseNow() }()

	proxy.delay.Store(int64(5 * time.Second))
	started := time.Now()
	send(t, ctx, c, hello(capable, nil))
	frames := readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	if frames[len(frames)-1]["type"] != "replay.failed" {
		t.Fatalf("got %v", frames[len(frames)-1])
	}
	// Presence snapshot and replay read each get one step budget.
	if d := time.Since(started); d > 4*time.Second {
		t.Fatalf("took %v: the failure is not bounded by the step timeout", d)
	}
}

// A hydrate failure must not leave a partial burst behind: nothing from the
// replay is delivered, the cursor has nothing to advance past, and the client
// learns the replay failed.
func TestReplay_HydrateFailure_DeliversNothingPartial(t *testing.T) {
	ts := newTestServer(t, context.Background())
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "down", http.StatusServiceUnavailable)
	}))
	defer stub.Close()
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())
	user := uuid.NewString()
	seedEvents(t, ts.srv.store, user, 2)  // plain events that could be delivered…
	seedCompactRef(t, ts.srv.store, user) // …and one that needs the failing hydrate

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	c := dialUser(t, ts, ctx, user)
	defer c.CloseNow()
	send(t, ctx, c, hello(capable, nil))
	frames := readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	if frames[len(frames)-1]["type"] != "replay.failed" {
		t.Fatalf("got %v", frames[len(frames)-1])
	}
	if n := len(eventFrames(frames)); n != 0 {
		t.Fatalf("%d events were delivered from a replay that failed; the client's cursor would skip the rest", n)
	}
}

// Messages that no longer exist are a permanent fact, not a failure: the replay
// completes with what can be shown.
func TestReplay_MessagesGoneFromTheStore_AreDroppedAndTheReplayStillCompletes(t *testing.T) {
	ts := newTestServer(t, context.Background())
	user := uuid.NewString()
	var kept string
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var req struct{ MessageIDs []string }
		_ = json.NewDecoder(r.Body).Decode(&req)
		out := map[string]map[string]any{}
		if len(req.MessageIDs) > 0 { // answer for the first id only
			kept = req.MessageIDs[0]
			out[kept] = map[string]any{"messageId": kept, "orgId": uuid.NewString(), "clientMsgId": "c",
				"conversationId": uuid.NewString(), "senderId": uuid.NewString(), "body": "hi",
				"occurredAt": "2026-10-07T09:00:00Z"}
		}
		_ = json.NewEncoder(w).Encode(out)
	}))
	defer stub.Close()
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())
	seedCompactRef(t, ts.srv.store, user)
	seedCompactRef(t, ts.srv.store, user)

	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	c := dialUser(t, ts, ctx, user)
	defer c.CloseNow()
	send(t, ctx, c, hello(capable, nil))
	frames := readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	if frames[len(frames)-1]["type"] != "replay.done" {
		t.Fatalf("a vanished message must not fail the replay: %v", frames[len(frames)-1])
	}
	if n := len(eventFrames(frames)); n != 1 {
		t.Fatalf("delivered %d hydrated events, want the 1 that still exists", n)
	}
}

// The client goes away while the hello is waiting on hydration. The server
// abandons it (the dependency call is cancelled), leaks nothing, and the same
// user's next connection replays normally — exactly once.
func TestReplay_ReconnectDuringHydration(t *testing.T) {
	ts := newTestServer(t, context.Background())
	var inflight, cancelled atomic.Int32
	var respond atomic.Bool
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if respond.Load() {
			var req struct{ MessageIDs []string }
			_ = json.NewDecoder(r.Body).Decode(&req)
			out := map[string]map[string]any{}
			for _, id := range req.MessageIDs {
				out[id] = map[string]any{"messageId": id, "orgId": uuid.NewString(), "clientMsgId": "c",
					"conversationId": uuid.NewString(), "senderId": uuid.NewString(), "body": "hi", "occurredAt": "2026-10-07T09:00:00Z"}
			}
			_ = json.NewEncoder(w).Encode(out)
			return
		}
		_, _ = io.Copy(io.Discard, r.Body) // net/http only notices a hung-up client once the body is read
		inflight.Add(1)
		<-r.Context().Done() // hangs until the caller gives up
		cancelled.Add(1)
	}))
	defer stub.Close()
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())
	user := uuid.NewString()
	seedCompactRef(t, ts.srv.store, user)

	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	c1 := dialUser(t, ts, ctx, user)
	send(t, ctx, c1, hello(capable, nil))
	readUntil(t, ctx, c1, "ready")
	waitFor(t, "hydrate in flight", func() bool { return inflight.Load() >= 1 })
	_ = c1.Close(websocket.StatusGoingAway, "reconnecting")
	waitForHubCount(t, ts.hub, 0, 3*time.Second)
	waitFor(t, "the abandoned hydrate is cancelled", func() bool { return cancelled.Load() >= 1 })

	respond.Store(true)
	c2 := dialUser(t, ts, ctx, user)
	defer c2.CloseNow()
	send(t, ctx, c2, hello(capable, nil))
	frames := readUntilAny(t, ctx, c2, "replay.done", "replay.failed")
	if frames[len(frames)-1]["type"] != "replay.done" || len(eventFrames(frames)) != 1 {
		t.Fatalf("second connection's replay: %v", frames)
	}
}

// A token that expires while the replay is still waiting on its dependency
// closes the socket the usual way; no replay frame of either kind is produced for
// a connection that is already being closed.
func TestReplay_TokenExpiresDuringHydration_ClosesWithoutAReplayFrame(t *testing.T) {
	fastTicks(t, 40*time.Millisecond)
	ts := newTestServer(t, context.Background())
	ts.srv.cfg.TokenRenewLead = 0
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.Copy(io.Discard, r.Body)
		<-r.Context().Done()
	}))
	defer stub.Close()
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())
	user := uuid.NewString()
	seedCompactRef(t, ts.srv.store, user)

	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	c := ts.dial(t, ctx, ts.auth.mint(t, user, uuid.NewString(), uuid.NewString(), 2*time.Second))
	defer c.CloseNow()
	send(t, ctx, c, hello(capable, nil))
	frames, code := drain(t, ctx, c)
	if code != websocket.StatusPolicyViolation {
		t.Fatalf("close code = %d, want 1008 token expired", code)
	}
	if countType(frames, "replay.done")+countType(frames, "replay.failed") != 0 {
		t.Fatalf("a replay frame was sent for an expired, closing connection: %v", frames)
	}
	waitForHubCount(t, ts.hub, 0, 3*time.Second)
}

// helloOutcome runs one hello directly (no socket) and returns what it queued.
func helloOutcome(t *testing.T, claims *auth.Claims, f *clientFrame) []map[string]any {
	t.Helper()
	srv := &Server{store: newTestStore(t), hub: hub.New(), log: quiet()}
	conn := hub.NewConn(claims.UserID, uuid.NewString(), "")
	sess := &session{}
	sess.claims.Store(claims)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	srv.hello(ctx, conn, sess, f)
	var out []map[string]any
	for {
		select {
		case raw := <-conn.Send:
			var m map[string]any
			_ = json.Unmarshal(raw, &m)
			out = append(out, m)
		default:
			return out
		}
	}
}

func lastType(frames []map[string]any) any { return frames[len(frames)-1]["type"] }

func TestReplay_ExpiredCredentials_AreAnAuthFailure_NotAnOutage(t *testing.T) {
	claims := &auth.Claims{UserID: uuid.NewString(), OrgID: uuid.NewString(), Expiry: time.Now().Add(-time.Second)}
	frames := helloOutcome(t, claims, &clientFrame{Type: "hello", Caps: capable})
	f := frames[len(frames)-1]
	if f["type"] != "replay.failed" || f["reason"] != replayAuth || f["retryable"] != false {
		t.Fatalf("got %v, want a non-retryable auth failure", f)
	}
	if _, has := f["retryAfterMs"]; has {
		t.Fatal("a non-retryable failure must not suggest a retry time")
	}
	// A client that predates the frame is served exactly as before.
	if got := helloOutcome(t, claims, &clientFrame{Type: "hello"}); lastType(got) != "replay.done" {
		t.Fatalf("legacy client: %v", got)
	}
}

func TestReplay_ImpossibleCursor_IsABadRequest_ForCapableClientsOnly(t *testing.T) {
	claims := &auth.Claims{UserID: uuid.NewString(), OrgID: uuid.NewString(), Expiry: time.Now().Add(time.Hour)}
	for name, seq := range map[string]int64{
		"negative":      -5,
		"a day ahead":   time.Now().Add(24 * time.Hour).UnixMilli(),
		"absurdly high": 1 << 62,
	} {
		t.Run(name, func(t *testing.T) {
			frames := helloOutcome(t, claims, &clientFrame{Type: "hello", Caps: capable, LastSeenSeq: i64(seq)})
			f := frames[len(frames)-1]
			if f["type"] != "replay.failed" || f["reason"] != replayBadRequest || f["retryable"] != false {
				t.Fatalf("got %v", f)
			}
			if got := helloOutcome(t, claims, &clientFrame{Type: "hello", LastSeenSeq: i64(seq)}); lastType(got) != "replay.done" {
				t.Fatalf("legacy client must be served as before: %v", got)
			}
		})
	}
	// A cursor a few seconds ahead (producer clock skew) is fine.
	ok := time.Now().Add(5 * time.Second).UnixMilli()
	if got := helloOutcome(t, claims, &clientFrame{Type: "hello", Caps: capable, LastSeenSeq: i64(ok)}); lastType(got) != "replay.done" {
		t.Fatalf("clock-skewed cursor refused: %v", got)
	}
}

func TestReplay_HelloRepeatedTooSoon_CapableClientIsToldWhenToRetry(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	user := uuid.NewString()
	c := dialUser(t, ts, ctx, user)
	defer c.CloseNow()

	send(t, ctx, c, hello(capable, nil))
	readUntilAny(t, ctx, c, "replay.done", "replay.failed")
	send(t, ctx, c, hello(capable, nil)) // immediately again
	f := readUntilAny(t, ctx, c, "replay.failed")
	got := f[len(f)-1]
	if got["reason"] != replayTooSoon || got["retryable"] != true {
		t.Fatalf("got %v", got)
	}
	if after, _ := got["retryAfterMs"].(float64); after < float64(helloMinInterval.Milliseconds())-2000 {
		t.Fatalf("retryAfterMs = %v: the retry would be refused again", after)
	}

	// A legacy client's repeated hello is still refused silently, as before.
	c2 := dialUser(t, ts, ctx, uuid.NewString())
	defer c2.CloseNow()
	send(t, ctx, c2, hello(nil, nil))
	readUntilAny(t, ctx, c2, "replay.done")
	send(t, ctx, c2, hello(nil, nil))
	send(t, ctx, c2, map[string]any{"type": "ping"})
	pong := readUntilAny(t, ctx, c2, "pong", "replay.failed")
	if pong[len(pong)-1]["type"] != "pong" {
		t.Fatalf("legacy client was sent %v", pong[len(pong)-1])
	}
}

func TestRetryAfter_AlwaysClearsTheHelloMinimum(t *testing.T) {
	for _, elapsed := range []time.Duration{0, time.Second, 5 * time.Second, 9 * time.Second, 40 * time.Second} {
		for i := 0; i < 50; i++ {
			got := retryAfter(elapsed)
			if elapsed < helloMinInterval && elapsed+got < helloMinInterval {
				t.Fatalf("elapsed %v + retryAfter %v lands before the %v minimum", elapsed, got, helloMinInterval)
			}
			if got < time.Second || got > helloMinInterval+4*time.Second {
				t.Fatalf("retryAfter(%v) = %v out of bounds", elapsed, got)
			}
		}
	}
}

package server

import (
	"context"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"runtime"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/contract"
	"github.com/task-board/ws-gateway/internal/hydrate"
	"github.com/task-board/ws-gateway/internal/store"
)

// End-to-end: a real websocket against the real handler and Redis, with the
// dependency a hello needs made slow or broken. The property under test is that
// the connection stays serviceable — pings answered, closes noticed — while it is.

// delayRedisProxy forwards TCP to the test Redis, holding each client chunk back
// for the current delay.
type delayRedisProxy struct {
	ln    net.Listener
	delay atomic.Int64 // nanoseconds
}

func newDelayRedisProxy(t *testing.T, target string) *delayRedisProxy {
	t.Helper()
	u, err := url.Parse(target)
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	p := &delayRedisProxy{ln: ln}
	t.Cleanup(func() { _ = ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				up, err := net.Dial("tcp", u.Host)
				if err != nil {
					_ = c.Close()
					return
				}
				go func() { _, _ = io.Copy(c, up); _ = c.Close() }()
				buf := make([]byte, 64<<10)
				for {
					n, err := c.Read(buf)
					if n > 0 {
						if d := time.Duration(p.delay.Load()); d > 0 {
							time.Sleep(d)
						}
						if _, werr := up.Write(buf[:n]); werr != nil {
							break
						}
					}
					if err != nil {
						break
					}
				}
				_ = up.Close()
				_ = c.Close()
			}()
		}
	}()
	return p
}

func (p *delayRedisProxy) url() string { return "redis://" + p.ln.Addr().String() + "/0" }

func shortHelloSteps(t *testing.T, d time.Duration) {
	t.Helper()
	old := helloStepTimeout
	helloStepTimeout = d
	t.Cleanup(func() { helloStepTimeout = old })
}

// seedCompactRef puts one message.created reference in the user's replay outbox,
// so a hello has something to hydrate.
func seedCompactRef(t *testing.T, st *store.Store, userID string) {
	t.Helper()
	ref := contract.TryCompact(&contract.Event{
		Type: "message.created", EventID: uuid.NewString(), MessageID: uuid.NewString(),
	}, nil)
	if err := st.AppendOutbox(context.Background(), userID, time.Now().UnixMilli(), ref); err != nil {
		t.Fatalf("seed outbox: %v", err)
	}
}

func quiet() *slog.Logger { return slog.New(slog.NewTextHandler(io.Discard, nil)) }

// A stuck hydrate used to park the read loop for the whole call: pings went
// unanswered and a client's close was not even noticed.
func TestE2E_StuckHydrate_DoesNotFreezeTheConnection(t *testing.T) {
	ts := newTestServer(t, context.Background())
	release := make(chan struct{})
	var calls atomic.Int32
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		select {
		case <-release:
		case <-r.Context().Done():
		}
		http.Error(w, "late", http.StatusServiceUnavailable)
	}))
	defer stub.Close()
	defer close(release)
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())

	user := uuid.NewString()
	seedCompactRef(t, ts.srv.store, user)

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := ts.dial(t, ctx, ts.auth.mint(t, user, uuid.NewString(), uuid.NewString(), time.Minute))

	send(t, ctx, c, map[string]any{"type": "hello"})
	readUntil(t, ctx, c, "ready")
	waitFor(t, "hydrate to be in flight", func() bool { return calls.Load() >= 1 })

	// The hello is now blocked on its dependency. The connection must still work.
	started := time.Now()
	send(t, ctx, c, map[string]any{"type": "ping"})
	readUntil(t, ctx, c, "pong")
	if d := time.Since(started); d > time.Second {
		t.Fatalf("pong took %v while a hello was stuck; the read loop is blocked", d)
	}

	// And a client close is noticed promptly, with the hello cancelled with it.
	_ = c.Close(websocket.StatusNormalClosure, "bye")
	waitForHubCount(t, ts.hub, 0, 2*time.Second)
}

func TestE2E_SlowRedis_HelloIsBoundedAndPingStaysResponsive(t *testing.T) {
	shortHelloSteps(t, time.Second)
	real := newTestStore(t)
	_ = real
	proxy := newDelayRedisProxy(t, testRedisURL())
	st, err := store.New(proxy.url())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = st.Close() })

	ts := newTestServer(t, context.Background())
	ts.srv.store = st

	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	// Slow from the very first byte, so even the connect-time presence
	// registration (three Redis calls) is stalled while the client talks.
	proxy.delay.Store(int64(4 * time.Second))
	c := ts.dial(t, ctx, ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute))
	defer func() {
		proxy.delay.Store(0)
		_ = c.Close(websocket.StatusNormalClosure, "")
		waitForHubCount(t, ts.hub, 0, 3*time.Second)
	}()

	helloAt := time.Now()
	send(t, ctx, c, map[string]any{"type": "hello"})
	readUntil(t, ctx, c, "ready")

	send(t, ctx, c, map[string]any{"type": "ping"})
	pingAt := time.Now()
	readUntil(t, ctx, c, "pong")
	if d := time.Since(pingAt); d > 500*time.Millisecond {
		t.Fatalf("pong took %v with the replay read stalled", d)
	}

	// The stalled replay read is abandoned at its own deadline, not left to hang:
	// no replay.done is sent (the client's cursor must not advance past a gap),
	// and the connection is still up.
	time.Sleep(1500 * time.Millisecond)
	if time.Since(helloAt) < helloStepTimeout {
		t.Fatal("test timing off")
	}
	proxy.delay.Store(0)
	send(t, ctx, c, map[string]any{"type": "ping"})
	readUntil(t, ctx, c, "pong")
	if ts.hub.Count() != 1 {
		t.Fatal("a slow replay read must not drop the connection")
	}
}

func TestE2E_FailingHydrate_StillClosesForRetry(t *testing.T) {
	ts := newTestServer(t, context.Background())
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "down", http.StatusServiceUnavailable)
	}))
	defer stub.Close()
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())
	user := uuid.NewString()
	seedCompactRef(t, ts.srv.store, user)

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	c := ts.dial(t, ctx, ts.auth.mint(t, user, uuid.NewString(), uuid.NewString(), time.Minute))
	send(t, ctx, c, map[string]any{"type": "hello"})
	frames, code := drain(t, ctx, c)
	if countType(frames, "replay.done") != 0 {
		t.Fatal("replay.done must not be sent after a failed hydrate")
	}
	if code != websocket.StatusTryAgainLater {
		t.Fatalf("close code = %d, want 1013 'replay unavailable' so the client retries", code)
	}
}

func TestE2E_RepeatedHelloOnTheWireRunsOnce(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := ts.dial(t, ctx, ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute))
	for i := 0; i < 5; i++ {
		send(t, ctx, c, map[string]any{"type": "hello"})
	}
	readUntil(t, ctx, c, "ready")
	readUntil(t, ctx, c, "replay.done")

	// A sixth ping proves the stream has been fully processed in order; any
	// further hello would have produced a second ready before this pong.
	send(t, ctx, c, map[string]any{"type": "ping"})
	f := readUntil(t, ctx, c, "pong")
	if f["type"] != "pong" {
		t.Fatalf("unexpected %v", f)
	}
}

func TestE2E_SustainedGarbageClosesTheSocket(t *testing.T) {
	ts := newTestServer(t, context.Background())
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c := ts.dial(t, ctx, ts.auth.mint(t, uuid.NewString(), uuid.NewString(), uuid.NewString(), time.Minute))

	done := make(chan websocket.StatusCode, 1)
	go func() {
		for {
			if _, _, err := c.Read(ctx); err != nil {
				done <- websocket.CloseStatus(err)
				return
			}
		}
	}()
	for i := 0; i < violationBurst*3; i++ {
		if err := c.Write(ctx, websocket.MessageText, []byte("not json")); err != nil {
			break
		}
	}
	select {
	case code := <-done:
		if code != websocket.StatusPolicyViolation {
			t.Fatalf("close code = %d, want 1008", code)
		}
	case <-ctx.Done():
		t.Fatal("garbage flood did not close the connection")
	}
	waitForHubCount(t, ts.hub, 0, 2*time.Second)
}

// A hello still running when the socket goes away must not leave presence behind
// or a goroutine running.
func TestE2E_CloseDuringPendingHello_CleansUp(t *testing.T) {
	ts := newTestServer(t, context.Background())
	release := make(chan struct{})
	stub := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		select {
		case <-release:
		case <-r.Context().Done():
		}
	}))
	defer stub.Close()
	defer close(release)
	ts.srv.hydrator = hydrate.New(stub.URL, "", quiet())

	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	cycle := func() {
		user := uuid.NewString()
		seedCompactRef(t, ts.srv.store, user)
		c := ts.dial(t, ctx, ts.auth.mint(t, user, uuid.NewString(), uuid.NewString(), time.Minute))
		send(t, ctx, c, map[string]any{"type": "hello"})
		readUntil(t, ctx, c, "ready")
		_ = c.Close(websocket.StatusNormalClosure, "bye")
		waitForHubCount(t, ts.hub, 0, 2*time.Second)
	}
	cycle() // warm up the HTTP machinery so it is part of the baseline
	stub.CloseClientConnections()
	goroutineCountSettled() // let other tests' stragglers exit first
	baseline := goroutineCountSettled()

	for i := 0; i < 6; i++ {
		cycle()
	}
	stub.CloseClientConnections()
	if after := goroutineCountSettled(); after > baseline+3 {
		buf := make([]byte, 1<<20)
		buf = buf[:runtime.Stack(buf, true)]
		t.Logf("%s", buf)
		t.Fatalf("goroutines: %d baseline, %d after six closes during a pending hello; the worker leaked", baseline, after)
	}
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", what)
}

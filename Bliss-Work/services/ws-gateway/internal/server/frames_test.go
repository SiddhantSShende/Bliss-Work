package server

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/prometheus/client_golang/prometheus/testutil"

	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

// Read-loop routing, rate limits and the frame worker, with a fake clock and a
// stand-in for the slow dependency, so every assertion here is deterministic.

var t0 = time.Unix(1_800_000_000, 0)

type dispatchRig struct {
	s      *Server
	conn   *hub.Conn
	sess   *session
	cancel context.CancelFunc

	mu      sync.Mutex
	handled []string      // frame types the worker ran, in order
	gate    chan struct{} // when non-nil, the worker blocks on it
}

func newDispatchRig(t *testing.T) *dispatchRig {
	t.Helper()
	r := &dispatchRig{}
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	r.s = &Server{log: log, helloBudget: newUserBudget(userHelloPerSec, userHelloBurst, time.Hour, 1000)}
	r.conn = hub.NewConn("user-1", "conn-1", "")
	r.sess = &session{limits: newFrameLimits(t0)}
	r.sess.claims.Store(&auth.Claims{UserID: "user-1", OrgID: "org-1"})
	ctx, cancel := context.WithCancel(context.Background())
	r.cancel = cancel
	r.sess.worker = &frameWorker{s: r.s, ctx: ctx, conn: r.conn, sess: r.sess}
	r.sess.worker.handle = func(ctx context.Context, f *clientFrame) {
		r.mu.Lock()
		gate := r.gate
		r.mu.Unlock()
		if gate != nil {
			select {
			case <-gate:
			case <-ctx.Done():
				return
			}
		}
		r.mu.Lock()
		r.handled = append(r.handled, f.Type)
		r.mu.Unlock()
	}
	t.Cleanup(func() {
		cancel()
		r.sess.worker.wait(2 * time.Second)
	})
	return r
}

func (r *dispatchRig) block() chan struct{} {
	g := make(chan struct{})
	r.mu.Lock()
	r.gate = g
	r.mu.Unlock()
	return g
}

func (r *dispatchRig) handledTypes() []string {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]string(nil), r.handled...)
}

func (r *dispatchRig) settle(t *testing.T) {
	t.Helper()
	if !r.sess.worker.wait(2 * time.Second) {
		t.Fatal("worker did not drain")
	}
}

func (r *dispatchRig) send(frame string, now time.Time) verdict {
	return r.s.dispatchFrame(context.Background(), r.conn, r.sess, websocket.MessageText, []byte(frame), now)
}

func closed(c *hub.Conn) bool {
	select {
	case <-c.Done:
		return true
	default:
		return false
	}
}

const (
	pingFrame  = `{"type":"ping"}`
	helloFrame = `{"type":"hello","lastSeenSeq":5}`
	ackFrame   = `{"type":"message.ack","messageIds":["a","b"]}`
	renewFrame = `{"type":"auth.renew","token":"t"}`
)

// ── normal traffic ───────────────────────────────────────────────────────────

func TestDispatch_NormalClientBehaviourIsNeverRefused(t *testing.T) {
	r := newDispatchRig(t)
	now := t0
	if v := r.send(helloFrame, now); v != verdictQueued {
		t.Fatalf("hello: %v", v)
	}
	// A client's steady state: a ping every 20 s, an ack flush every 500 ms,
	// signalling when in a call. Ten simulated minutes, nothing refused.
	for i := 0; i < 1200; i++ {
		now = now.Add(500 * time.Millisecond)
		if i%40 == 0 {
			if v := r.send(pingFrame, now); v != verdictHandled {
				t.Fatalf("ping at %v: %v", now, v)
			}
		}
		if v := r.send(ackFrame, now); v != verdictHandled {
			t.Fatalf("ack at %v: %v", now, v)
		}
		if i%5 == 0 {
			if v := r.send(`{"type":"typing","toUserId":"p","state":"start"}`, now); v != verdictQueued {
				t.Fatalf("typing: %v", v)
			}
			// The simulated clock runs far faster than the real one; let the worker
			// keep pace so the test measures the limits, not goroutine scheduling.
			r.settle(t)
		}
	}
	if closed(r.conn) {
		t.Fatal("a conforming client was closed")
	}
	if v := r.send(`{"type":"subscribe"}`, now); v != verdictIgnored {
		t.Fatalf("unknown type must be ignored, got %v", v)
	}
}

func TestDispatch_PingIsAnsweredInlineAndLimited(t *testing.T) {
	r := newDispatchRig(t)
	for i := 0; i < pingBurst; i++ {
		if v := r.send(pingFrame, t0); v != verdictHandled {
			t.Fatalf("ping %d: %v", i, v)
		}
	}
	if len(r.conn.Send) != pingBurst {
		t.Fatalf("pongs queued = %d, want %d (answered on the read loop, no worker involved)", len(r.conn.Send), pingBurst)
	}
	if v := r.send(pingFrame, t0); v != verdictRateLimited {
		t.Fatalf("ping past the burst: %v", v)
	}
	// 0.5/s sustained: two seconds buys one more.
	if v := r.send(pingFrame, t0.Add(2*time.Second)); v != verdictHandled {
		t.Fatalf("after refill: %v", v)
	}
}

func TestDispatch_AckBurstThenLimitThenRefill(t *testing.T) {
	r := newDispatchRig(t)
	for i := 0; i < ackBurst; i++ {
		if v := r.send(ackFrame, t0); v != verdictHandled {
			t.Fatalf("ack %d: %v", i, v)
		}
	}
	if v := r.send(ackFrame, t0); v != verdictRateLimited {
		t.Fatalf("ack past the burst: %v", v)
	}
	if v := r.send(ackFrame, t0.Add(time.Second)); v != verdictHandled {
		t.Fatalf("ack after a second of refill: %v", v)
	}
}

func TestDispatch_OversizeAckFrameIsRefusedWholesale(t *testing.T) {
	r := newDispatchRig(t)
	ids := make([]string, 400)
	for i := range ids {
		ids[i] = strings.Repeat("a", 36)
	}
	raw, _ := json.Marshal(map[string]any{"type": "message.ack", "messageIds": ids})
	if len(raw) <= maxAckFrameBytes {
		t.Fatalf("test frame too small: %d", len(raw))
	}
	if v := r.send(string(raw), t0); v != verdictOversize {
		t.Fatalf("got %v", v)
	}
}

func TestDispatch_PerTypeSizeCeilings(t *testing.T) {
	big := strings.Repeat("x", 20_000)
	for name, c := range map[string]struct {
		frame string
		want  verdict
	}{
		"ping":  {`{"type":"ping","pad":"` + big[:300] + `"}`, verdictOversize},
		"hello": {`{"type":"hello","pad":"` + big[:600] + `"}`, verdictOversize},
		"renew": {`{"type":"auth.renew","token":"` + big + `"}`, verdictOversize},
	} {
		r := newDispatchRig(t)
		if v := r.send(c.frame, t0); v != c.want {
			t.Errorf("%s: got %v, want %v", name, v, c.want)
		}
	}
}

// ── duplicates ───────────────────────────────────────────────────────────────

func TestDispatch_RepeatedHelloDoesNotRepeatTheExpensiveWork(t *testing.T) {
	r := newDispatchRig(t)
	gate := r.block()

	if v := r.send(helloFrame, t0); v != verdictQueued {
		t.Fatalf("first hello: %v", v)
	}
	// While it is still running, and after it, within the minimum interval.
	for i := 0; i < 5; i++ {
		if v := r.send(helloFrame, t0.Add(time.Duration(i)*time.Second)); v != verdictDuplicate {
			t.Fatalf("repeat %d: %v", i, v)
		}
	}
	close(gate)
	r.settle(t)
	if got := r.handledTypes(); len(got) != 1 {
		t.Fatalf("hello ran %d times, want exactly once: %v", len(got), got)
	}
	if v := r.send(helloFrame, t0.Add(5*time.Second)); v != verdictDuplicate {
		t.Fatalf("hello inside the minimum interval: %v", v)
	}
	if v := r.send(helloFrame, t0.Add(helloMinInterval+time.Second)); v != verdictQueued {
		t.Fatalf("a deliberate later re-sync must be allowed: %v", v)
	}
}

func TestDispatch_RenewalIsSingleFlightAndLimited(t *testing.T) {
	r := newDispatchRig(t)
	gate := r.block()
	if v := r.send(renewFrame, t0); v != verdictQueued {
		t.Fatalf("first renew: %v", v)
	}
	if v := r.send(renewFrame, t0.Add(time.Second)); v != verdictDuplicate {
		t.Fatalf("renew while one is pending: %v", v)
	}
	close(gate)
	r.settle(t)

	// Burst of 3 per the gateway's own three nudges per lifetime; then limited.
	now := t0.Add(2 * time.Second)
	r.mu.Lock()
	r.gate = nil
	r.mu.Unlock()
	var got []verdict
	for i := 0; i < 6; i++ {
		got = append(got, r.send(renewFrame, now))
		r.settle(t)
	}
	limited := 0
	for _, v := range got {
		if v == verdictRateLimited {
			limited++
		}
	}
	if limited < 2 {
		t.Fatalf("a rapid run of renewals was not limited: %v", got)
	}
	// A client following the protocol (one per ~20 s) is never limited.
	r2 := newDispatchRig(t)
	for i := 0; i < 50; i++ {
		if v := r2.send(renewFrame, t0.Add(time.Duration(i)*20*time.Second)); v != verdictQueued {
			t.Fatalf("protocol-conforming renewal %d: %v", i, v)
		}
		r2.settle(t)
	}
}

// ── malformed, binary and sustained abuse ────────────────────────────────────

func TestDispatch_MalformedAndBinaryFramesAreRefused(t *testing.T) {
	r := newDispatchRig(t)
	for _, bad := range []string{`{not json`, ``, `[1,2,3]`, `"str"`, `{"type":`, strings.Repeat("{", 100)} {
		if v := r.send(bad, t0); v != verdictMalformed {
			t.Errorf("%q: got %v", bad, v)
		}
	}
	if v := r.s.dispatchFrame(context.Background(), r.conn, r.sess, websocket.MessageBinary, []byte{1, 2, 3}, t0); v != verdictBinary {
		t.Errorf("binary: %v", v)
	}
	if closed(r.conn) {
		t.Fatal("a handful of bad frames must not close the connection")
	}
}

func TestDispatch_SustainedMalformedTrafficClosesTheConnection(t *testing.T) {
	r := newDispatchRig(t)
	before := testutil.ToFloat64(wsmetrics.FrameAbuseClosesTotal)
	for i := 0; i < violationBurst+5; i++ {
		r.send(`garbage`, t0)
	}
	if !closed(r.conn) {
		t.Fatal("a flood of malformed frames must close the connection")
	}
	if code, text := closeFrameFor(r.conn); code != websocket.StatusPolicyViolation || text != closeReasonAbuse {
		t.Fatalf("close = %d %q", code, text)
	}
	if testutil.ToFloat64(wsmetrics.FrameAbuseClosesTotal) <= before {
		t.Fatal("the abuse close must be counted")
	}
}

func TestDispatch_OccasionalBadFrameIsForgiven_IndefinitelyAtASlowRate(t *testing.T) {
	r := newDispatchRig(t)
	now := t0
	for i := 0; i < 500; i++ { // one bad frame every 2 s, an hour of them
		now = now.Add(2 * time.Second)
		r.send(`garbage`, now)
	}
	if closed(r.conn) {
		t.Fatal("a slow trickle of bad frames must not accumulate into a close")
	}
}

func TestDispatch_FloodIsRefusedBeforeParsing_AndEventuallyCloses(t *testing.T) {
	r := newDispatchRig(t)
	rejected := 0
	for i := 0; i < allFramesBurst+violationBurst+10; i++ {
		// Valid, ignorable frames: only the global bucket can refuse these.
		if r.send(`{"type":"subscribe"}`, t0) == verdictRateLimited {
			rejected++
		}
	}
	if rejected == 0 {
		t.Fatal("the global frame budget never engaged")
	}
	if !closed(r.conn) {
		t.Fatal("a sustained flood must end in a close")
	}
}

// ── per-user hello budget across connections ─────────────────────────────────

func TestDispatch_CyclingConnectionsCannotRepeatHelloPastTheUserBudget(t *testing.T) {
	r := newDispatchRig(t)
	budget := r.s.helloBudget
	conns := make([]*dispatchRig, 0, userHelloBurst+2)
	for i := 0; i < userHelloBurst+2; i++ {
		c := newDispatchRig(t)
		c.s.helloBudget = budget // one server, one budget, many connections
		conns = append(conns, c)
	}
	var refused []int
	for i, c := range conns {
		if v := c.send(helloFrame, t0); v == verdictUserBudget {
			refused = append(refused, i)
		}
	}
	if len(refused) != 2 {
		t.Fatalf("refused connections = %v, want the last two", refused)
	}
	for _, i := range refused {
		if !closed(conns[i].conn) {
			t.Fatalf("connection %d should have been closed", i)
		}
		if code, _ := closeFrameFor(conns[i].conn); code != websocket.StatusTryAgainLater {
			t.Fatalf("close code = %d, want 1013 so the client backs off", code)
		}
	}
	// A different user is unaffected, and the budget refills over time.
	other := newDispatchRig(t)
	other.s.helloBudget = budget
	other.sess.claims.Store(&auth.Claims{UserID: "user-2"})
	if v := other.send(helloFrame, t0); v != verdictQueued {
		t.Fatalf("other user: %v", v)
	}
	late := newDispatchRig(t)
	late.s.helloBudget = budget
	if v := late.send(helloFrame, t0.Add(10*time.Second)); v != verdictQueued {
		t.Fatalf("after refill: %v", v)
	}
}

func TestUserBudget_IsBounded(t *testing.T) {
	u := newUserBudget(1, 1, time.Minute, 100)
	for i := 0; i < 10_000; i++ {
		u.allow(fmt.Sprintf("user-%d", i), t0)
	}
	u.mu.Lock()
	n := len(u.buckets)
	u.mu.Unlock()
	if n > 100 {
		t.Fatalf("budget map grew to %d entries, bound is 100", n)
	}
}

func TestTokenBucket_RefillsAtItsRateAndCapsAtBurst(t *testing.T) {
	b := newTokenBucket(2, 4, t0)
	for i := 0; i < 4; i++ {
		if !b.allow(t0) {
			t.Fatalf("burst token %d refused", i)
		}
	}
	if b.allow(t0) {
		t.Fatal("empty bucket admitted")
	}
	if !b.allow(t0.Add(500*time.Millisecond)) || b.allow(t0.Add(500*time.Millisecond)) {
		t.Fatal("0.5s at 2/s buys exactly one token")
	}
	// A long idle period refills to the burst, not beyond it.
	later := t0.Add(time.Hour)
	n := 0
	for b.allow(later) {
		n++
	}
	if n != 4 {
		t.Fatalf("after idling, %d tokens available, want the burst of 4", n)
	}
}

// ── the worker: ordering, bounds, cancellation ───────────────────────────────

func TestWorker_RunsSlowFramesInArrivalOrder_WhileTheReaderStaysFree(t *testing.T) {
	r := newDispatchRig(t)
	gate := r.block()
	want := []string{"hello", "auth.renew", "typing", "rtc.ice", "call.end"}
	frames := []string{
		helloFrame, renewFrame, `{"type":"typing","toUserId":"p","state":"start"}`,
		`{"type":"rtc.ice","toUserId":"p"}`, `{"type":"call.end","toUserId":"p","callId":"c"}`,
	}
	start := time.Now()
	for i, f := range frames {
		if v := r.send(f, t0.Add(time.Duration(i)*time.Second)); v != verdictQueued {
			t.Fatalf("%s: %v", f, v)
		}
	}
	// Dispatch returned immediately although the first frame is stuck: the read
	// loop is free, and inline frames are still answered.
	if time.Since(start) > time.Second {
		t.Fatal("dispatch blocked behind a stuck handler")
	}
	if v := r.send(pingFrame, t0.Add(10*time.Second)); v != verdictHandled || len(r.conn.Send) != 1 {
		t.Fatal("ping must be answered while the worker is stuck")
	}
	close(gate)
	r.settle(t)
	got := r.handledTypes()
	if strings.Join(got, ",") != strings.Join(want, ",") {
		t.Fatalf("order = %v, want %v", got, want)
	}
}

func TestWorker_QueueIsBoundedInFramesAndBytes(t *testing.T) {
	r := newDispatchRig(t)
	r.block() // never released: the worker is permanently stuck
	typing := `{"type":"typing","toUserId":"p","state":"start"}`
	queued, full := 0, 0
	for i := 0; i < workerQueueFrames+10; i++ {
		switch v := r.send(typing, t0); v {
		case verdictQueued:
			queued++
		case verdictQueueFull:
			full++
		default:
			t.Fatalf("unexpected %v", v)
		}
	}
	// One frame is taken by the (stuck) worker itself, so the queue holds the cap.
	if queued < workerQueueFrames || queued > workerQueueFrames+1 || full == 0 {
		t.Fatalf("queued=%d full=%d; the queue must stop at ~%d", queued, full, workerQueueFrames)
	}
	if closed(r.conn) {
		t.Fatal("shedding frames for a slow dependency must not punish the client")
	}

	// Bytes: a few large frames exhaust the byte budget long before the frame cap.
	r2 := newDispatchRig(t)
	r2.block()
	big := `{"type":"rtc.offer","toUserId":"p","sdp":"` + strings.Repeat("s", 90_000) + `"}`
	accepted := 0
	for i := 0; i < 6; i++ {
		if r2.send(big, t0) == verdictQueued {
			accepted++
		}
	}
	// The first is picked up by the worker (its bytes are released), so the queue
	// itself holds at most workerQueueBytes worth beyond it.
	if accepted > 1+workerQueueBytes/90_000 {
		t.Fatalf("accepted %d large frames; the byte bound is not holding", accepted)
	}
}

func TestWorker_CancellationDiscardsPendingWorkAndClearsTheDuplicateGuard(t *testing.T) {
	r := newDispatchRig(t)
	r.block()
	r.send(helloFrame, t0)
	r.send(`{"type":"typing","toUserId":"p","state":"start"}`, t0)
	r.cancel() // the connection closed
	if !r.sess.worker.wait(2 * time.Second) {
		t.Fatal("worker did not stop after cancellation")
	}
	if got := r.handledTypes(); len(got) != 0 {
		t.Fatalf("handled %v after cancellation", got)
	}
	if v := r.send(helloFrame, t0.Add(time.Minute)); v != verdictIgnored {
		t.Fatalf("a closed connection must not accept more work, got %v", v)
	}
}

func TestWorker_HoldsNoGoroutineWhileIdle(t *testing.T) {
	r := newDispatchRig(t)
	r.send(`{"type":"typing","toUserId":"p","state":"start"}`, t0)
	r.settle(t)
	r.sess.worker.mu.Lock()
	running := r.sess.worker.running
	r.sess.worker.mu.Unlock()
	if running {
		t.Fatal("worker must exit once its queue drains")
	}
	// ...and starts again on demand.
	r.send(`{"type":"typing","toUserId":"p","state":"stop"}`, t0)
	r.settle(t)
	if got := r.handledTypes(); len(got) != 2 {
		t.Fatalf("handled %v", got)
	}
}

func TestWorker_PanicInAHandlerDoesNotKillTheLoopOrTheProcess(t *testing.T) {
	r := newDispatchRig(t)
	var n atomic.Int32
	r.sess.worker.handle = func(ctx context.Context, f *clientFrame) {
		if n.Add(1) == 1 {
			panic("boom")
		}
	}
	r.send(`{"type":"typing","toUserId":"p","state":"start"}`, t0)
	r.send(`{"type":"typing","toUserId":"p","state":"stop"}`, t0)
	r.settle(t)
	if n.Load() != 2 {
		t.Fatalf("handler ran %d times; a panic must not stop later frames", n.Load())
	}
}

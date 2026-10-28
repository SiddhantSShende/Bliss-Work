package server

import (
	"context"
	"encoding/json"
	"sync"
	"time"

	"github.com/coder/websocket"

	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/safego"
)

// ── Why the read loop does no dependency work ────────────────────────────────
//
// coder/websocket answers the peer's control frames — including the pong to the
// server's own ping, and a client's close — from inside Read. A goroutine that
// is not in Read is therefore deaf: while readLoop sat in a hello's Redis and
// HTTP calls (up to three 5 s hydrate attempts), a call-block check (2 s per
// cache miss) or a renewal's JWKS lookup, the writer's ping went unanswered, hit
// its 10 s timeout, and closed a perfectly healthy socket — which reconnected
// into another hello against the same slow dependency (audit F-13).
//
// readLoop now only reads, validates and routes:
//
//   - ping and message.ack are cheap and non-blocking (an in-memory enqueue), so
//     they run right there;
//   - hello, auth.renew and the rtc/typing/call relay frames touch Redis, HTTP or
//     the verifier, so they are handed to the connection's frameWorker, which runs
//     them one at a time, IN ARRIVAL ORDER.
//
// In-order matters for correctness, not just tidiness: a renewal must be applied
// before the signalling frame behind it is attributed to the session, and the
// hello burst must finish before later frames are interleaved with it. A single
// worker per connection preserves exactly the ordering readLoop gave before.

// Per-frame-type size ceilings, in bytes. The websocket read limit (32 KiB) still
// bounds everything; these are the sizes the SHIPPED clients can produce, with
// headroom, for the frames that have no business being large.
const (
	maxPingFrameBytes  = 256
	maxHelloFrameBytes = 512
	// 64 ids × ~40 bytes ≈ 2.6 KiB; WsClient sends at most 32 per frame.
	maxAckFrameBytes = 8 << 10
	// An access token carries the membership list, so it grows with the number
	// of orgs a person belongs to.
	maxRenewFrameBytes = 16 << 10
	// A message id is a UUID (36 bytes); anything longer is not an id.
	maxAckIDLen = 64
)

// Worker queue bounds, per connection. The byte bound exists because a queued
// frame can be an SDP offer of up to 32 KiB: counting frames alone would let a
// stuck dependency pin tens of megabytes per socket.
const (
	workerQueueFrames = 32
	workerQueueBytes  = 256 << 10
)

// Rates are derived from what the shipped clients actually send:
//
//	ping        WsClient: one per 20 s.
//	hello       WsClient: one per socket, on open.
//	message.ack WsClient: flushed every 500 ms, one frame per conversation bucket,
//	            ≤ 32 ids each — a reconnect that replays 200 events across many
//	            conversations legitimately sends dozens in one flush.
//	auth.renew  the gateway asks at most 3× per token lifetime, ≥ 20 s apart, and
//	            the client retries once after a refusal.
//
// Everything is far above what a conforming client does and far below what
// hurts: the point is to make abuse cheap to refuse, not to constrain use.
const (
	allFramesPerSec = 250 // matches the 200/s rtc budget plus headroom for control frames
	allFramesBurst  = 500

	pingPerSec = 0.5
	pingBurst  = 5

	ackPerSec = 50
	ackBurst  = 200

	renewPerSec = 0.1 // one per 10 s sustained
	renewBurst  = 3

	// A refused frame costs one violation; a connection that exhausts the budget is
	// closed. 50 up front, refilling 2/s: a client with an occasional bug is fine,
	// a flood of garbage is gone in a fraction of a second.
	violationPerSec = 2
	violationBurst  = 50

	// A second hello on the same connection is a bug. Repeats are tolerated no
	// faster than this, which still permits a deliberate re-sync.
	helloMinInterval = 10 * time.Second

	// Across ALL of one user's connections: a reconnect storm for a person with a
	// few devices fits in the burst, cycling connections to repeat the expensive
	// hello does not.
	userHelloPerSec = 0.2
	userHelloBurst  = 6
)

// Reasons a connection is closed by this file. Each maps to a close code in
// closeFrameFor.
const (
	closeReasonAbuse      = "rate limit exceeded"
	closeReasonHelloLimit = "hello rate limited"
)

// frameLimits holds one connection's rate state. It is touched only by the read
// loop goroutine, so it needs no lock.
type frameLimits struct {
	all, ping, ack, renew, violations tokenBucket
	lastHello                         time.Time
	helloSeen                         bool
}

func newFrameLimits(now time.Time) frameLimits {
	return frameLimits{
		all:        newTokenBucket(allFramesPerSec, allFramesBurst, now),
		ping:       newTokenBucket(pingPerSec, pingBurst, now),
		ack:        newTokenBucket(ackPerSec, ackBurst, now),
		renew:      newTokenBucket(renewPerSec, renewBurst, now),
		violations: newTokenBucket(violationPerSec, violationBurst, now),
	}
}

// verdict is what dispatchFrame did with a frame. Returned for tests.
type verdict string

const (
	verdictHandled     verdict = "handled" // run inline
	verdictQueued      verdict = "queued"  // handed to the worker
	verdictIgnored     verdict = "ignored" // unknown type, deliberately ignored
	verdictBinary      verdict = "binary"
	verdictMalformed   verdict = "malformed"
	verdictOversize    verdict = "oversize"
	verdictRateLimited verdict = "rate_limited"
	verdictDuplicate   verdict = "duplicate"
	verdictQueueFull   verdict = "queue_full"
	verdictUserBudget  verdict = "user_hello_budget"
)

// dispatchFrame validates one inbound websocket message and routes it. It never
// blocks on a dependency. now is passed in so tests are deterministic.
func (s *Server) dispatchFrame(ctx context.Context, conn *hub.Conn, sess *session, typ websocket.MessageType, data []byte, now time.Time) verdict {
	lim := &sess.limits
	if typ != websocket.MessageText {
		// No shipped client sends binary frames.
		return s.refuse(conn, lim, verdictBinary, now, true)
	}
	if !lim.all.allow(now) {
		// Refused before parsing: the point of the global bucket is that a flood
		// costs the gateway almost nothing.
		return s.refuse(conn, lim, verdictRateLimited, now, true)
	}
	var f clientFrame
	if err := json.Unmarshal(data, &f); err != nil {
		return s.refuse(conn, lim, verdictMalformed, now, true)
	}

	switch f.Type {
	case "ping":
		if len(data) > maxPingFrameBytes {
			return s.refuse(conn, lim, verdictOversize, now, true)
		}
		if !lim.ping.allow(now) {
			return s.refuse(conn, lim, verdictRateLimited, now, true)
		}
		s.runFrame(ctx, conn, sess, &f)
		return verdictHandled

	case "message.ack":
		if len(data) > maxAckFrameBytes {
			return s.refuse(conn, lim, verdictOversize, now, true)
		}
		if !lim.ack.allow(now) {
			return s.refuse(conn, lim, verdictRateLimited, now, true)
		}
		s.runFrame(ctx, conn, sess, &f)
		return verdictHandled

	case "hello":
		if len(data) > maxHelloFrameBytes {
			return s.refuse(conn, lim, verdictOversize, now, true)
		}
		if lim.helloSeen && now.Sub(lim.lastHello) < helloMinInterval {
			// A capable client is told when to try again rather than left waiting
			// for a replay.done that this hello will never produce.
			s.refuseHello(conn, &f, replayTooSoon, now.Sub(lim.lastHello))
			return s.refuse(conn, lim, verdictDuplicate, now, true)
		}
		if s.helloBudget != nil && !s.helloBudget.allow(sess.claims.Load().UserID, now) {
			// Cycling connections to repeat the hello. Closing with 1013 is the
			// existing "try again later" signal; the client's backoff does the rest.
			wsmetrics.FramesRejectedTotal.WithLabelValues(string(verdictUserBudget)).Inc()
			conn.CloseWithReason(closeReasonHelloLimit)
			return verdictUserBudget
		}
		return s.queue(conn, sess, lim, &f, len(data), now, func() { lim.helloSeen, lim.lastHello = true, now })

	case "auth.renew":
		if len(data) > maxRenewFrameBytes {
			return s.refuse(conn, lim, verdictOversize, now, true)
		}
		if !lim.renew.allow(now) {
			return s.refuse(conn, lim, verdictRateLimited, now, true)
		}
		return s.queue(conn, sess, lim, &f, len(data), now, nil)

	case "rtc.offer", "rtc.answer", "rtc.ice", "rtc.cancel", "typing",
		"call.invite", "call.accept", "call.decline", "call.cancel", "call.end":
		return s.queue(conn, sess, lim, &f, len(data), now, nil)

	default:
		// "subscribe" and any unknown frames are ignored (fan-out is implicit).
		return verdictIgnored
	}
}

// queue hands a frame to the connection's worker. A duplicate hello/renewal
// while one is still pending is refused as a violation; a full queue sheds the
// frame without penalising the client (it is the dependency that is slow).
func (s *Server) queue(conn *hub.Conn, sess *session, lim *frameLimits, f *clientFrame, size int, now time.Time, accepted func()) verdict {
	if sess.worker == nil {
		return verdictIgnored
	}
	switch sess.worker.submit(f, size) {
	case submitOK:
		if accepted != nil {
			accepted()
		}
		return verdictQueued
	case submitDuplicate:
		if f.Type == "hello" {
			s.refuseHello(conn, f, replayTooSoon, 0)
		}
		return s.refuse(conn, lim, verdictDuplicate, now, true)
	case submitClosed:
		return verdictIgnored
	default:
		if f.Type == "hello" {
			s.refuseHello(conn, f, replayUnavailable, 0)
		}
		return s.refuse(conn, lim, verdictQueueFull, now, false)
	}
}

// refuse counts a refused frame and, when it is the client's fault, spends one
// violation; a connection with none left is closed.
func (s *Server) refuse(conn *hub.Conn, lim *frameLimits, v verdict, now time.Time, violation bool) verdict {
	wsmetrics.FramesRejectedTotal.WithLabelValues(string(v)).Inc()
	if violation && !lim.violations.allow(now) {
		wsmetrics.FrameAbuseClosesTotal.Inc()
		s.log.Warn("ws closing: sustained invalid or excessive client traffic", "conn", conn.ConnID, "last", string(v))
		conn.CloseWithReason(closeReasonAbuse)
	}
	return v
}

// ── frameWorker ──────────────────────────────────────────────────────────────

type submitResult int

const (
	submitOK submitResult = iota
	submitDuplicate
	submitFull
	submitClosed
)

// frameWorker runs a connection's slow frames one at a time, in order.
//
// It holds no goroutine while idle: the first queued frame starts one, and it
// exits when the queue drains — so the per-socket cost of this design is zero for
// the (vast) majority of the time a socket has nothing slow to do. At most one
// goroutine exists per connection, and its queue is bounded in frames and bytes.
type frameWorker struct {
	s    *Server
	ctx  context.Context
	conn *hub.Conn
	sess *session

	// handle runs one frame; nil means s.runFrame. A field so tests can stand in
	// for a slow dependency without needing one.
	handle func(ctx context.Context, f *clientFrame)

	mu          sync.Mutex
	queue       []queuedFrame
	bytes       int
	running     bool
	helloQueued bool // a hello is queued or running
	renewQueued bool // an auth.renew is queued or running
	wg          sync.WaitGroup
}

type queuedFrame struct {
	f    *clientFrame
	size int
}

func (w *frameWorker) submit(f *clientFrame, size int) submitResult {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.ctx.Err() != nil {
		return submitClosed
	}
	switch f.Type {
	case "hello":
		if w.helloQueued {
			return submitDuplicate
		}
	case "auth.renew":
		if w.renewQueued {
			return submitDuplicate
		}
	}
	if len(w.queue) >= workerQueueFrames || w.bytes+size > workerQueueBytes {
		return submitFull
	}
	w.queue = append(w.queue, queuedFrame{f, size})
	w.bytes += size
	switch f.Type {
	case "hello":
		w.helloQueued = true
	case "auth.renew":
		w.renewQueued = true
	}
	if !w.running {
		w.running = true
		w.wg.Add(1)
		go w.run()
	}
	return submitOK
}

func (w *frameWorker) run() {
	defer w.wg.Done()
	for {
		w.mu.Lock()
		if w.ctx.Err() != nil || len(w.queue) == 0 {
			w.queue, w.bytes, w.running = nil, 0, false
			w.helloQueued, w.renewQueued = false, false
			w.mu.Unlock()
			return
		}
		item := w.queue[0]
		w.queue[0] = queuedFrame{}
		w.queue = w.queue[1:]
		w.bytes -= item.size
		w.mu.Unlock()

		safego.Guard(w.s.log, "server.frame", func() {
			if w.handle != nil {
				w.handle(w.ctx, item.f)
				return
			}
			w.s.runFrame(w.ctx, w.conn, w.sess, item.f)
		})

		w.mu.Lock()
		switch item.f.Type {
		case "hello":
			w.helloQueued = false
		case "auth.renew":
			w.renewQueued = false
		}
		w.mu.Unlock()
	}
}

// wait blocks until the worker has stopped or the timeout passes, reporting
// whether it stopped. Called after the connection context is cancelled, when
// every handler's dependency call is being cancelled with it.
func (w *frameWorker) wait(timeout time.Duration) bool {
	done := make(chan struct{})
	go func() { w.wg.Wait(); close(done) }()
	select {
	case <-done:
		return true
	case <-time.After(timeout):
		return false
	}
}

// frameTimeout bounds one frame's dependency work. Hello is the long one: a
// presence snapshot, a replay read and up to three hydrate attempts.
func frameTimeout(typ string) time.Duration {
	switch typ {
	case "hello":
		return 30 * time.Second
	case "auth.renew":
		return 8 * time.Second
	default:
		return 5 * time.Second
	}
}

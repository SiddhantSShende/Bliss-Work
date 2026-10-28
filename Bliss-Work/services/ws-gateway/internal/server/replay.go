package server

import (
	"context"
	"math/rand/v2"
	"time"

	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

// ── Explicit replay outcomes ─────────────────────────────────────────────────
//
// A hello ends in exactly one of two frames: `replay.done` (the catch-up burst
// is complete) or, for a client that has said it understands it, `replay.failed`
// (it could not be completed, and why). Before this, a Redis failure during the
// replay read left the socket open with neither, and the client — whose cursor
// only advances when events arrive — had no way to learn that its catch-up never
// happened.
//
// ── Compatibility ────────────────────────────────────────────────────────────
// Capability negotiation, not a version bump: a client that can act on the frame
// lists "replay.failed" in its hello's `caps`. Without it the frame is never sent
// (a client that does not know it would log "unrecognized frame" and carry on
// believing nothing was wrong). Such a legacy client gets what the hydrate
// failure already gave it: the socket is closed (1013), and the client's normal
// backoff-and-reconnect resends the cursor it had, so the events — still in the
// outbox — are replayed on the next attempt.

const capReplayFailed = "replay.failed"

// Reasons carried by replay.failed. Bounded and free of internal detail: they
// say what the client may do, not what broke.
const (
	// replayUnavailable: a dependency failed or timed out. Retryable; the cursor is
	// unchanged and nothing from this attempt was delivered, so a retry cannot
	// duplicate or skip anything.
	replayUnavailable = "unavailable"
	// replayTooSoon: this hello came sooner after the previous one than the gateway
	// allows. Retryable after retryAfterMs.
	replayTooSoon = "too_soon"
	// replayAuth: the credentials the hello arrived with are no longer valid. Not
	// retryable on this socket; the client's renewal/reconnect path owns it.
	replayAuth = "auth"
	// replayBadRequest: the hello itself is unacceptable (an impossible cursor).
	// Not retryable as sent; the client drops its cursor and asks for a fresh replay.
	replayBadRequest = "bad_request"
)

// closeReasonReplayUnavailable closes a legacy client whose replay failed; 1013.
const closeReasonReplayUnavailable = "replay unavailable"

// maxCursorFuture is how far ahead of this gateway's clock a client's cursor may
// be. Event timestamps come from producers whose clocks differ by seconds, never
// by an hour; beyond that the cursor is not a cursor.
const maxCursorFuture = time.Hour

// Outcomes for ws_replay_outcomes_total.
const (
	outcomeOK          = "ok"
	outcomeUnavailable = "unavailable"
	outcomeAuth        = "auth"
	outcomeBadRequest  = "bad_request"
	outcomeTooSoon     = "too_soon"
	outcomeCancelled   = "cancelled"
)

// wants reports whether the hello declared the capability.
func (f *clientFrame) wants(capability string) bool {
	for _, c := range f.Caps {
		if c == capability {
			return true
		}
	}
	return false
}

// retryAfter is how long a client should wait before repeating a hello that
// failed `elapsed` after it started: past the gateway's own minimum interval
// between hellos (so the retry is not itself refused), plus jitter so clients
// that failed together do not retry together.
func retryAfter(elapsed time.Duration) time.Duration {
	wait := helloMinInterval - elapsed
	if wait < time.Second {
		wait = time.Second
	}
	return wait + time.Duration(rand.Int64N(int64(3*time.Second)))
}

// replayFailedFrame is the wire form. Reasons are the constants above.
func replayFailedFrame(reason string, retryable bool, after time.Duration) map[string]any {
	m := map[string]any{"type": "replay.failed", "reason": reason, "retryable": retryable}
	if retryable {
		m["retryAfterMs"] = after.Milliseconds()
	}
	return m
}

// failFrameTimeout bounds delivering the failure frame itself.
const failFrameTimeout = 2 * time.Second

// failReplay ends a hello whose catch-up did not complete. It records the
// outcome and tells the client in the way it can understand.
//
// It does not take the hello's context: a hello that failed BECAUSE its own 30 s
// deadline passed has an expired context and a perfectly healthy socket, and that
// is exactly when the client most needs to be told. Only a closed connection
// (conn.Done) means there is nobody left to tell.
//
// closeLegacy says what to do for a client that cannot be told. For a failed
// dependency call that has always been "close it, it reconnects" (hydration);
// for the Redis read it is not, because deployed clients reset their backoff on
// every open and a Redis blip would turn into a fleet-wide redial loop.
func (s *Server) failReplay(conn *hub.Conn, f *clientFrame, outcome, reason string, retryable, closeLegacy bool, started time.Time) {
	select {
	case <-conn.Done:
		wsmetrics.ReplayOutcomesTotal.WithLabelValues(outcomeCancelled).Inc()
		return
	default:
	}
	wsmetrics.ReplayOutcomesTotal.WithLabelValues(outcome).Inc()
	if f.wants(capReplayFailed) {
		ctx, cancel := context.WithTimeout(context.Background(), failFrameTimeout)
		defer cancel()
		s.deliverJSONCtx(ctx, conn, replayFailedFrame(reason, retryable, retryAfter(time.Since(started))))
		return
	}
	if closeLegacy && outcome == outcomeUnavailable {
		conn.CloseWithReason(closeReasonReplayUnavailable)
	}
}

// refuseHello answers a hello the gateway will not run (it arrived inside
// helloMinInterval, or the connection's frame queue is full). The read loop calls
// it; it must not block, so the frame is enqueued like a pong. Clients that did not
// ask for replay.failed are told nothing, as before.
func (s *Server) refuseHello(conn *hub.Conn, f *clientFrame, reason string, since time.Duration) {
	if !f.wants(capReplayFailed) {
		return
	}
	outcome := outcomeTooSoon
	if reason == replayUnavailable {
		outcome = outcomeUnavailable
	}
	wsmetrics.ReplayOutcomesTotal.WithLabelValues(outcome).Inc()
	s.enqueueJSON(conn, replayFailedFrame(reason, true, retryAfter(since)))
}

// cursorAcceptable reports whether a client's replay cursor can be a position in
// the outbox: not negative, and not an hour into the future.
func cursorAcceptable(seq *int64, now time.Time) bool {
	if seq == nil {
		return true
	}
	return *seq >= 0 && *seq <= now.Add(maxCursorFuture).UnixMilli()
}

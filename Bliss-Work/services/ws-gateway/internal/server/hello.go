package server

import (
	"context"
	"encoding/json"
	"time"

	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

// onHello sends ready and replays the catch-up buffer.
//
// The hello burst (ready + presence snapshot + per-user replay) is a known,
// in-order batch that can legitimately exceed the send buffer when a client
// reconnects after accumulating a backlog. It is delivered with BACKPRESSURE
// (deliverCtx blocks until writeLoop drains a slot) rather than the non-blocking
// drop-and-close used for live fan-out. Without this, a backlog larger than
// sendChanCap trips conn.Close() and tears the socket down ~immediately, and the
// client reconnects into the same overflow forever — a connect→replay→overflow→
// disconnect loop. A genuinely stuck client is still bounded: writeLoop's
// writeTimeout fails the write, cancels ctx, and deliverCtx then returns false.
func (s *Server) onHello(ctx context.Context, conn *hub.Conn, sess *session, lastSeenSeq *int64) {
	s.hello(ctx, conn, sess, &clientFrame{Type: "hello", LastSeenSeq: lastSeenSeq})
}

// hello is onHello for a parsed frame, which also carries the client's caps.
func (s *Server) hello(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	lastSeenSeq := f.LastSeenSeq
	started := time.Now()
	defer func() { wsmetrics.HelloDurationSeconds.Observe(time.Since(started).Seconds()) }()
	// Every exit that is not a completed replay or an explicit failure below —
	// most importantly this hello's own deadline expiring while the socket is fine —
	// ends in a replay.failed for a client that understands it, never in silence.
	finished := false
	defer func() {
		if !finished {
			s.failReplay(conn, f, outcomeUnavailable, replayUnavailable, true, false, started)
		}
	}()

	if !s.deliverJSONCtx(ctx, conn, map[string]string{
		"type":   "ready",
		"userId": sess.claims.Load().UserID,
		"orgId":  sess.claims.Load().OrgID,
	}) {
		return
	}

	// Authoritative presence snapshot so a (re)connecting client renders correct
	// online/offline state immediately, rather than waiting for the next 20s poll
	// or for the next transition event from a peer.
	if s.presence != nil {
		// The snapshot should include this very connection, whose presence is
		// registered beside the read loop (serveConn) — give it a moment.
		sess.awaitRegistered(ctx, helloStepTimeout)
		sctx, cancel := context.WithTimeout(ctx, helloStepTimeout)
		raw, err := s.presence.OnlineSnapshot(sctx, sess.claims.Load().OrgID)
		cancel()
		if err != nil {
			// Skipped, as before: the client's own presence poll fills it in.
			wsmetrics.StageError(wsmetrics.StageHello, err)
		} else if !deliverCtx(ctx, conn, raw) {
			return
		}
	}

	// A capable client is told, explicitly, about a hello that cannot succeed as
	// sent. Legacy clients keep the old treatment of both (served as usual).
	if f.wants(capReplayFailed) {
		if !cursorAcceptable(lastSeenSeq, started) {
			finished = true
			s.failReplay(conn, f, outcomeBadRequest, replayBadRequest, false, false, started)
			return
		}
		if c := sess.claims.Load(); !c.Expiry.IsZero() && started.After(c.Expiry) {
			finished = true
			s.failReplay(conn, f, outcomeAuth, replayAuth, false, false, started)
			return
		}
	}

	var seq int64
	if lastSeenSeq != nil {
		seq = *lastSeenSeq
	}
	rctx, cancel := context.WithTimeout(ctx, helloStepTimeout)
	events, truncated, err := s.store.Replay(rctx, sess.claims.Load().UserID, seq)
	cancel()
	if err != nil {
		wsmetrics.StageError(wsmetrics.StageHello, err)
		if ctx.Err() == nil {
			s.log.Error("replay failed", "user", sess.claims.Load().UserID, "err", err)
		}
		finished = true
		// Not closeLegacy: see failReplay.
		s.failReplay(conn, f, outcomeUnavailable, replayUnavailable, true, false, started)
		return
	}
	// Some entries may be compact {eventId, messageId} references rather than
	// full events (message.created only — see contract.TryCompact). Resolve
	// them to full JSON here, server-side, so the client never sees the
	// compact form — its wire contract is unchanged either way.
	if s.hydrator != nil {
		hydrated, err := s.hydrator.Hydrate(ctx, events)
		if err != nil {
			// Do NOT send replay.done and do NOT replay the rest: the client's
			// cursor advances past whatever it receives, so a replay with the
			// message.created entries missing is a permanent loss on that client.
			// There is no resync frame in the protocol, but a closed socket is one
			// the client already handles — it reconnects and sends the cursor it
			// had before this attempt, and the entries are still in the outbox.
			// (A cancelled ctx means the socket is already going away.)
			if ctx.Err() == nil {
				s.log.Error("replay hydrate failed; nothing from this replay was delivered",
					"user", sess.claims.Load().UserID, "entries", len(events), "err", err)
			}
			finished = true
			s.failReplay(conn, f, outcomeUnavailable, replayUnavailable, true, true, started)
			return
		}
		events = hydrated
	}
	for _, raw := range events {
		if !deliverCtx(ctx, conn, raw) {
			return
		}
	}

	// Close the catch-up burst explicitly. Everything above already happened, so
	// a client that announced it would re-toast up to 200 events on every launch
	// and reconnect. The client cannot infer the boundary on its own: events
	// carry SERVER timestamps, and a client whose clock disagrees would either
	// silence live events or announce replayed ones. Sent even when the replay
	// was empty, so the client always leaves catch-up mode.
	//
	// `truncated` tells the client whether this burst was the FULL backlog
	// since its cursor or only the most recent maxReplayHard of it (see
	// store.Replay's doc comment). Without this, a client whose backlog
	// exceeded the cap advanced its cursor past the gap believing it was
	// caught up — silent, permanent loss of everything older than the cap.
	// Omitted (false) when there was nothing to truncate, so old/new servers
	// and old/new clients both see a well-formed frame either way.
	if s.deliverJSONCtx(ctx, conn, map[string]any{"type": "replay.done", "truncated": truncated}) {
		finished = true
		wsmetrics.ReplayOutcomesTotal.WithLabelValues(outcomeOK).Inc()
	}
}

// helloStepTimeout (a variable only so tests can shorten it) bounds each Redis step of a hello (presence snapshot, replay
// read). A healthy Redis answers in milliseconds; this only ever fires when it is
// stuck, and it fires inside the hello's own 30 s deadline.
var helloStepTimeout = 5 * time.Second

// deliverCtx pushes one frame to the connection's outbound buffer with
// backpressure: it blocks until writeLoop frees a slot, the connection closes,
// or ctx is done. Returns false if the frame could not be delivered (caller
// stops). Use this for the connect-time hello/replay burst; use enqueueJSON's
// non-blocking drop-and-close for LIVE traffic where a slow consumer is shed.
func deliverCtx(ctx context.Context, conn *hub.Conn, raw []byte) bool {
	select {
	case conn.Send <- raw:
		return true
	case <-conn.Done:
		return false
	case <-ctx.Done():
		return false
	}
}

// deliverJSONCtx marshals v and delivers it with backpressure (see deliverCtx).
// A marshal error is treated as "nothing to send" (true) so it never fails the
// whole hello.
func (s *Server) deliverJSONCtx(ctx context.Context, conn *hub.Conn, v any) bool {
	b, err := json.Marshal(v)
	if err != nil {
		return true
	}
	return deliverCtx(ctx, conn, b)
}

// enqueueJSON marshals v and pushes it; on a full buffer it closes the conn.
func (s *Server) enqueueJSON(conn *hub.Conn, v any) {
	b, err := json.Marshal(v)
	if err != nil {
		return
	}
	select {
	case conn.Send <- b:
	default:
		conn.Close()
	}
}

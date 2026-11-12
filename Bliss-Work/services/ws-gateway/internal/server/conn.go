package server

import (
	"context"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/safego"
	"github.com/task-board/ws-gateway/internal/signal"
	"github.com/task-board/ws-gateway/internal/store"
)

const (
	pingTimeout  = 10 * time.Second
	writeTimeout = 10 * time.Second

	// writerStopWait bounds how long connection cleanup waits for writeLoop to
	// return before withdrawing presence. A heartbeat in flight is bounded by
	// pingTimeout; this only has to cover the common case, and a wedged Redis
	// fails the removal too.
	writerStopWait = 5 * time.Second

	// workerStopWait is the same bound for the frame worker. Every handler's
	// dependency call is cancelled with the connection, so this is a backstop.
	workerStopWait = 5 * time.Second
)

// pingInterval is how often writeLoop pings the client, checks token expiry and
// (see renew.go) asks for renewal. A variable only so tests can run a tick
// without waiting out the production interval, like heartbeatInterval.
var pingInterval = 20 * time.Second

// heartbeatInterval is how often writeLoop re-stamps presence. A variable only
// so tests can run a beat without waiting out the production interval.
var heartbeatInterval = store.PresenceHeartbeatInterval

// session holds the mutable per-connection auth state.
//
// claims is an atomic.Pointer, not a plain field: auth.renew (readLoop's
// goroutine) swaps it wholesale on every token refresh, and writeLoop's own
// goroutine now reads it every heartbeat tick (see writeLoop's doc comment)
// — two goroutines, one shared pointer, so a plain field would be a genuine
// data race the moment writeLoop started reading it.
type session struct {
	claims  atomic.Pointer[auth.Claims]
	rtcRate signal.Limiter
	// limits is the read loop's per-connection rate state (frames.go); worker runs
	// the frames that need a dependency. Both are nil/zero in tests that call the
	// frame handlers directly.
	limits frameLimits
	worker *frameWorker
	// registered is closed when connect-time presence registration has finished
	// (or timed out). nil in tests that build a session by hand.
	registered chan struct{}
}

// awaitRegistered waits, up to d, for the connection's presence registration.
func (sess *session) awaitRegistered(ctx context.Context, d time.Duration) {
	if sess.registered == nil {
		return
	}
	select {
	case <-sess.registered:
	case <-ctx.Done():
	case <-time.After(d):
	}
}

func (s *Server) serveConn(parent context.Context, ws *websocket.Conn, claims *auth.Claims) {
	// Counted so a graceful shutdown can wait for every connection's cleanup (the
	// presence withdrawal below) instead of racing process exit. Registered first so
	// it runs last. Hijacked sockets are invisible to http.Server.Shutdown.
	s.activeConns.Add(1)
	defer s.activeConns.Add(-1)
	connID := uuid.NewString()
	conn := hub.NewConn(claims.UserID, connID, claims.SessionID)
	conn.AuthzVersion.Store(claims.AuthzVersion)
	conn.OrgID = claims.OrgID
	sess := &session{limits: newFrameLimits(time.Now())}
	sess.claims.Store(claims)

	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	sess.worker = &frameWorker{s: s, ctx: ctx, conn: conn, sess: sess}

	// Enforce per-node and per-user connection caps BEFORE registering presence.
	// On rejection, close with 1013 (Try Again Later) so a connection storm or a
	// runaway reconnect loop can't exhaust this pod's memory/goroutines.
	if !s.hub.Add(conn, s.cfg.MaxConnections, s.cfg.MaxConnsPerUser) {
		s.log.Warn("ws rejected: connection cap reached",
			"user", claims.UserID, "conn", connID, "node_total", s.hub.Count())
		_ = ws.Close(websocket.StatusTryAgainLater, "connection limit reached")
		return
	}

	// Register presence for EVERY organization this person belongs to, not just
	// the one this socket is signed in to.
	//
	// One person, one presence: being at their desk is a fact about them, not
	// about which workspace tab happens to be open. Before this, a member of two
	// orgs working in A showed as offline to everyone in B — and would have,
	// indefinitely, because nothing about them was going to change.
	//
	// The org's online set is keyed by the MEMBERSHIP user id, which differs per
	// org for the same person, so each org gets its own id from the claim rather
	// than claims.UserID. Verify guarantees the current membership is in the
	// list, so the single-org case is just a loop of one.
	//
	// Done off the connection's critical path: registration is three Redis calls
	// per organisation, and until they returned the socket was neither read nor
	// pinged — a slow Redis froze every new connection before it could say hello.
	// Cleanup waits for it (below), so it can never land after the withdrawal.
	regDone := make(chan struct{})
	sess.registered = regDone
	safego.Go(s.log, "server.registerPresence", func() {
		defer close(regDone)
		rctx, rc := context.WithTimeout(ctx, registerPresenceTimeout)
		defer rc()
		s.registerPresence(rctx, claims, connID)
	})
	s.log.Info("ws connected", "user", claims.UserID, "conn", connID, "org", claims.OrgID,
		"orgs", len(claims.Memberships))

	// Closed when writeLoop has returned. Cleanup waits on it (see below).
	writerDone := make(chan struct{})

	defer func() {
		conn.Close()
		s.hub.Remove(conn)
		// Stop the heartbeat and wait for any in-flight TouchPresence to finish
		// BEFORE withdrawing presence. writeLoop runs on its own goroutine, so
		// without this a beat that started just before the socket closed could
		// ZADD this connection back in after RemovePresence's ZREM — a ghost
		// "online" entry that nothing removes until it goes stale (up to 120s).
		cancel()
		select {
		case <-writerDone:
		case <-time.After(writerStopWait):
			s.log.Warn("writeLoop did not stop before presence cleanup", "conn", connID)
		}
		// Same for any frame still being handled (a renewal's presence
		// reconciliation, a hello): its dependency calls were cancelled with ctx
		// above, and it must be finished before presence is withdrawn or it could
		// re-add what cleanup is about to remove.
		if !sess.worker.wait(workerStopWait) {
			s.log.Warn("frame worker did not stop before presence cleanup", "conn", connID)
		}
		// And for the registration itself, which was cancelled with ctx: removing
		// presence while it is still adding it would leave a ghost entry.
		select {
		case <-regDone:
		case <-time.After(workerStopWait):
			s.log.Warn("presence registration did not stop before cleanup", "conn", connID)
		}
		// Use a fresh short-lived context for cleanup (parent may be done).
		cleanupCtx, cc := context.WithTimeout(context.Background(), 3*time.Second)
		defer cc()
		// Mirror of the connect loop: this socket's presence is withdrawn from
		// every org it registered in, and each org decides independently whether
		// that was the person's last connection.
		//
		// Reads sess.claims (the LATEST, possibly-renewed membership list), not
		// the claims this function was called with: auth.renew already keeps
		// presence itself in sync with each renewal via reconcilePresence, but
		// if this read the original claims instead, it would re-add presence
		// for an org membership that renewal had removed (or leave a joined
		// org's presence never withdrawn), undoing that reconciliation the
		// moment the socket closed.
		for _, m := range sess.claims.Load().Memberships {
			if err := s.store.RemovePresence(cleanupCtx, m.UserID, s.nodeID, connID); err != nil {
				s.log.Error("remove presence failed", "err", err, "org", m.OrgID)
			}
			// The per-connection entry is gone; whether the PERSON is offline is
			// decided after a short grace so a reconnect doesn't flap the org.
			s.offlineAfterGrace(m.OrgID, m.UserID)
		}
		s.log.Info("ws disconnected", "user", claims.UserID, "conn", connID)
	}()

	safego.Go(s.log, "server.writeLoop", func() {
		defer close(writerDone)
		s.writeLoop(ctx, cancel, ws, conn, sess)
	})
	s.readLoop(ctx, ws, conn, sess)

	// readLoop also ends when THIS side decided to close from inside a frame
	// handler (CloseWithReason after a refused auth.renew, conn.Close after an
	// overfull buffer). writeLoop normally delivers the close frame, but the
	// deferred cancel() below can reach it first — it then abandons the socket
	// without closing it, and the client is left holding a half-dead connection
	// until its own pong timeout. Deliver the close here, once, before cancelling.
	select {
	case <-conn.Done:
		code, text := closeFrameFor(conn)
		_ = ws.Close(code, text)
	default:
	}
}

// registerPresence records this connection in every organisation the person
// belongs to; see serveConn for why it runs beside the read loop.
func (s *Server) registerPresence(ctx context.Context, claims *auth.Claims, connID string) {
	for _, m := range claims.Memberships {
		if err := s.store.AddPresence(ctx, m.UserID, s.nodeID, connID); err != nil {
			s.log.Error("add presence failed", "err", err, "org", m.OrgID)
		}
		becameOnline, err := s.store.AddOrgPresence(ctx, m.OrgID, m.UserID)
		if err != nil {
			s.log.Error("add org presence failed", "err", err, "org", m.OrgID)
		}
		// Broadcast presence.online ONLY on the absent→present transition (first
		// socket/tab), so org-mates flip the avatar live without one event per
		// tab. Evaluated per org: opening a second tab in A is not a transition
		// there, but it may well be the first signal B has seen.
		if becameOnline && s.presence != nil {
			s.presence.Online(ctx, m.OrgID, m.UserID)
		}
	}
}

// registerPresenceTimeout bounds the connect-time presence registration. Failures
// are logged and tolerated, as before: the heartbeat re-stamps the entry.
const registerPresenceTimeout = 8 * time.Second

// closeFrameFor maps why a connection is being closed locally to the WebSocket
// close code and text. Only valid after conn.Done has been observed closed —
// see hub.Conn.CloseReason for why that makes the read race-free.
func closeFrameFor(conn *hub.Conn) (websocket.StatusCode, string) {
	switch reason := conn.CloseReason(); reason {
	case "":
	case closeReasonHelloLimit, closeReasonReplayUnavailable:
		// The existing "try again later" signal; the client backs off.
		return websocket.StatusTryAgainLater, reason
	default:
		return websocket.StatusPolicyViolation, reason
	}
	return websocket.StatusInternalError, "send buffer full"
}


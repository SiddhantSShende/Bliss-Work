package server

import (
	"context"
	"encoding/json"
	"errors"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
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

// reconcilePresence updates presence for a token renewal's membership DELTA.
//
// Before this, auth.renew swapped sess.claims and stopped there — it never
// touched presence at all. Joining a new org left that org's members unaware
// this person was even connected until their next full reconnect. Leaving an
// org was worse: the person kept showing online, and reachable for RTC
// signaling (signal.Dispatcher.Forward gates delivery on presence), to every
// remaining member of an org they had just been removed from, for as long as
// the socket stayed open — auth-svc's own token-refresh contract says a
// membership change "reaches presence within one token lifetime without a
// re-login"; this is what makes that true on the ws-gateway side too.
//
// added orgs get AddPresence/AddOrgPresence, broadcasting presence.online on
// the absent→present transition — the same call connect-time registration
// makes. Removed orgs get RemovePresence/RemoveOrgPresenceIfLast,
// broadcasting presence.offline on the present→absent transition — the same
// call disconnect cleanup makes. An org present in both lists (the ordinary
// case: nothing changed) is touched by neither.
func (s *Server) reconcilePresence(ctx context.Context, conn *hub.Conn, oldMemberships, newMemberships []auth.Membership) {
	oldByOrg := make(map[string]string, len(oldMemberships)) // orgID -> member user id
	for _, m := range oldMemberships {
		oldByOrg[m.OrgID] = m.UserID
	}
	newByOrg := make(map[string]string, len(newMemberships))
	for _, m := range newMemberships {
		newByOrg[m.OrgID] = m.UserID
	}

	for orgID, userID := range newByOrg {
		if _, stillMember := oldByOrg[orgID]; stillMember {
			continue
		}
		if err := s.store.AddPresence(ctx, userID, s.nodeID, conn.ConnID); err != nil {
			s.log.Error("auth.renew: add presence failed", "err", err, "org", orgID)
		}
		becameOnline, err := s.store.AddOrgPresence(ctx, orgID, userID)
		if err != nil {
			s.log.Error("auth.renew: add org presence failed", "err", err, "org", orgID)
		}
		if becameOnline && s.presence != nil {
			s.presence.Online(ctx, orgID, userID)
		}
	}

	for orgID, userID := range oldByOrg {
		if _, stillMember := newByOrg[orgID]; stillMember {
			continue
		}
		if err := s.store.RemovePresence(ctx, userID, s.nodeID, conn.ConnID); err != nil {
			s.log.Error("auth.renew: remove presence failed", "err", err, "org", orgID)
		}
		becameOffline, err := s.store.RemoveOrgPresenceIfLast(ctx, orgID, userID)
		if err != nil {
			s.log.Error("auth.renew: remove org presence failed", "err", err, "org", orgID)
		}
		if becameOffline && s.presence != nil {
			s.presence.Offline(ctx, orgID, userID)
		}
	}
}

// writeLoop drains the send channel, writes a periodic ping, refreshes this
// connection's presence heartbeat, and tears the connection down on a
// slow/full client.
//
// ── Two tickers, deliberately ────────────────────────────────────────────────
//
// The presence heartbeat used to ride the ping ticker, which had one number
// doing two unrelated jobs. A ping detects a dead TCP connection and wants to
// be frequent; a presence write keeps a Redis entry fresh and wants to be as
// rare as the staleness window allows. Tied together at 20s, presence became
// the single largest source of Redis traffic in the platform — one 4-command
// write per socket per 20 seconds, before anyone sends a message.
//
// Separated, each is sized for its own job: pings stay at 20s, the heartbeat
// moves to 45s inside a 120s stale window, and the write rate more than halves
// without changing how fast a dead socket is noticed.
//
// Takes sess (not a frozen membership list) so each beat reads
// sess.claims.Load().Memberships fresh: a membership added or removed by
// auth.renew since this loop started must be reflected on the very next
// heartbeat, or a stale frozen list would either let a removed org's
// presence entry get silently re-created here (undoing reconcilePresence's
// removal) or never heartbeat a newly joined org's entry until it aged out.
func (s *Server) writeLoop(ctx context.Context, cancel context.CancelFunc, ws *websocket.Conn, conn *hub.Conn, sess *session) {
	pingTicker := time.NewTicker(pingInterval)
	defer pingTicker.Stop()
	beatTicker := time.NewTicker(heartbeatInterval)
	defer beatTicker.Stop()
	defer cancel()
	// This socket's own heartbeat count, for the presence TTL cadence. Per socket
	// by design: see store.TouchPresence.
	var beat uint64
	// Token-renewal reminders for the current expiry; this goroutine only.
	var nudge renewNudge
	renewLead := effectiveRenewLead(s.cfg.TokenRenewLead)

	for {
		select {
		case <-ctx.Done():
			return
		case <-conn.Done:
			// Slow consumer, remote close requested, or an explicit reason
			// from CloseWithReason (e.g. hub.CloseSession on session.revoked)
			// — see Conn.closeReason's doc comment for why reading it here,
			// after the receive above, needs no lock.
			code, text := closeFrameFor(conn)
			_ = ws.Close(code, text)
			return
		case payload := <-conn.Send:
			wctx, wc := context.WithTimeout(ctx, writeTimeout)
			err := ws.Write(wctx, websocket.MessageText, payload)
			wc()
			if err != nil {
				s.log.Debug("ws write failed", "err", err)
				return
			}
		case <-pingTicker.C:
			// The JWT is verified once, at the handshake — nothing after that
			// ever re-checks it against wall-clock time, so a connection opened
			// with a valid token stayed authorized for as long as the socket
			// itself stayed open, regardless of the token's own exp or the
			// user being deactivated/removed mid-session. auth.renew swaps in
			// a fresh token voluntarily, but nothing forces a client to send
			// it. Piggybacking the check on the ping tick (every pingInterval)
			// closes that gap without a third ticker: a client that has gone
			// past its token's exp gets force-closed here and has to
			// reconnect, which re-verifies from scratch.
			claims := sess.claims.Load()
			now := time.Now()
			if now.After(claims.Expiry) {
				s.log.Info("ws closing: token expired", "user", claims.UserID, "conn", conn.ConnID)
				wsmetrics.TokenExpiryClosesTotal.Inc()
				_ = ws.Close(websocket.StatusPolicyViolation, "token expired")
				return
			}
			// Ask the client to renew BEFORE the expiry above can fire (see
			// renew.go). A failed write is the same dead connection the ping
			// below would find.
			if nudge.due(now, claims.Expiry, renewLead) {
				if err := requestRenewal(ctx, ws); err != nil {
					s.log.Debug("ws renew request failed", "err", err)
					return
				}
			}
			pctx, pc := context.WithTimeout(ctx, pingTimeout)
			err := ws.Ping(pctx)
			pc()
			if err != nil {
				s.log.Debug("ws ping failed", "err", err)
				return
			}
		case <-beatTicker.C:
			// Presence is scored by the last time we heard from a connection
			// and is reaped on read, so a live socket has to say so
			// periodically or it ages out from under itself.
			//
			// A failure here is not fatal to the socket: the entry simply keeps
			// its previous score and, if Redis stays unreachable past the stale
			// window, the user is reported offline while still connected. That
			// is the correct way to be wrong — the alternative is reporting
			// people online because we cannot tell.
			//
			// Beaten for every organization this socket registered in, or the
			// orgs the person is not currently looking at would age out of the
			// stale window and show them offline while they are plainly
			// connected — which is the bug this whole path exists to fix.
			//
			// Never beat for a socket that is already closing: select picks
			// randomly among ready cases, so this tick can win over Done, and a
			// Touch after the connection's presence was (or is about to be)
			// removed resurrects it.
			if ctx.Err() != nil {
				return
			}
			select {
			case <-conn.Done:
				return
			default:
			}
			beat++
			tctx, tc := context.WithTimeout(ctx, pingTimeout)
			for _, m := range sess.claims.Load().Memberships {
				if err := s.store.TouchPresence(tctx, m.OrgID, m.UserID, s.nodeID, conn.ConnID, beat); err != nil {
					s.log.Warn("presence heartbeat failed", "err", err, "user", m.UserID, "org", m.OrgID)
				}
			}
			tc()
		}
	}
}

// readLoop reads client frames and routes them (see frames.go). It performs no
// dependency work itself, so it is always back in Read — where the library
// answers pongs and close frames — within microseconds.
func (s *Server) readLoop(ctx context.Context, ws *websocket.Conn, conn *hub.Conn, sess *session) {
	for {
		select {
		case <-ctx.Done():
			return
		case <-conn.Done:
			return
		default:
		}

		typ, data, err := ws.Read(ctx)
		if err != nil {
			return
		}
		s.dispatchFrame(ctx, conn, sess, typ, data, time.Now())
	}
}

type clientFrame struct {
	Type        string `json:"type"`
	LastSeenSeq *int64 `json:"lastSeenSeq"`
	// Caps are what a hello says the client understands (see replay.go).
	Caps       []string `json:"caps"`
	Token      string   `json:"token"`
	MessageIDs []string `json:"messageIds"`
	// rtc.* discriminants
	ToUserID             string `json:"toUserId"`
	OfferID              string `json:"offerId"`
	SDP                  string `json:"sdp"`
	Candidate            string `json:"candidate"`
	Reason               string `json:"reason"`
	ResumeFromChunkIndex *int64 `json:"resumeFromChunkIndex"`
	// typing discriminants
	ConversationID string `json:"conversationId"`
	State          string `json:"state"`
	// call discriminants
	CallID string `json:"callId"`
	Media  string `json:"media"`
}

// maxAckBatch caps a single message.ack frame size — a client that
// over-batches is throttled at the source.
const maxAckBatch = 64

// handleClientFrame parses and runs one frame synchronously. The read loop does
// not use it (it dispatches, see frames.go); it is the in-process entry point for
// code and tests that want a frame handled to completion.
func (s *Server) handleClientFrame(ctx context.Context, conn *hub.Conn, sess *session, data []byte) {
	var f clientFrame
	if err := json.Unmarshal(data, &f); err != nil {
		return
	}
	s.runFrame(ctx, conn, sess, &f)
}

// runFrame executes one validated frame under its own deadline, so a slow
// dependency delays that frame and nothing else.
func (s *Server) runFrame(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	fctx, cancel := context.WithTimeout(ctx, frameTimeout(f.Type))
	defer cancel()
	defer func() {
		if errors.Is(fctx.Err(), context.DeadlineExceeded) && ctx.Err() == nil {
			wsmetrics.StageError(wsmetrics.StageFrame, fctx.Err())
			s.log.Warn("frame handler exceeded its deadline", "type", f.Type, "conn", conn.ConnID)
		}
	}()

	switch f.Type {
	case "hello":
		s.hello(fctx, conn, sess, f)
	case "ping":
		s.enqueueJSON(conn, map[string]string{"type": "pong"})
	case "message.ack":
		// Phase 5: the recipient ack'd receipt of these messageIds. The
		// dispatcher batches per-recipient and POSTs to messaging-svc, which
		// is the canonical producer for MessageDelivered events.
		if s.dispatcher == nil {
			return
		}
		ids := f.MessageIDs
		if len(ids) > maxAckBatch {
			ids = ids[:maxAckBatch]
		}
		user := sess.claims.Load().UserID
		for _, id := range ids {
			if len(id) > maxAckIDLen {
				continue
			}
			s.dispatcher.Ack(user, id)
		}
	case "auth.renew":
		s.handleAuthRenew(fctx, conn, sess, f.Token)
	case "rtc.offer", "rtc.answer", "rtc.ice", "rtc.cancel":
		s.handleSignalingFrame(fctx, conn, sess, f)
	case "typing":
		s.handleTypingFrame(fctx, sess, f)
	case "call.invite", "call.accept", "call.decline", "call.cancel", "call.end":
		s.handleCallFrame(fctx, conn, sess, f)
	default:
		// "subscribe" and any unknown frames are ignored (fan-out is implicit).
	}
}

// handleSignalingFrame validates + routes one rtc.* frame.
//
//   - Rate-limit at MaxRatePerSec; reply with rtc.rate_limited if exceeded.
//   - Validate toUserId (uuid + not self).
//   - Forward via signal.Dispatcher; on unreachable, reply rtc.peer.unreachable.
//
// Cross-org sends are guarded inside the Dispatcher via the org claim.
func (s *Server) handleSignalingFrame(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	if s.signal == nil {
		return
	}
	if !sess.rtcRate.Allow(time.Now()) {
		if raw, err := signal.RateLimitedFrame(int(signal.RateWindow / time.Millisecond)); err == nil {
			select {
			case conn.Send <- raw:
			default:
				conn.Close()
			}
		}
		return
	}
	if f.ToUserID == "" || f.ToUserID == sess.claims.Load().UserID {
		// Bad target or self-send. Quietly drop.
		return
	}
	if !f.relayFieldsOK() {
		return
	}
	frame := signal.Frame{
		Type:                 f.Type,
		OfferID:              f.OfferID,
		SDP:                  f.SDP,
		Candidate:            f.Candidate,
		Reason:               f.Reason,
		ResumeFromChunkIndex: f.ResumeFromChunkIndex,
	}
	delivered := s.signal.Forward(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID, frame)
	if !delivered {
		if raw, err := signal.UnreachableFrame(f.OfferID, "offline"); err == nil {
			select {
			case conn.Send <- raw:
			default:
				conn.Close()
			}
		}
	}
}

// handleTypingFrame relays an ephemeral 1:1 typing hint to the peer. Unlike
// rtc.*, it is best-effort: a hint to an offline / cross-org peer is silently
// dropped (no peer.unreachable echo), and an over-budget connection is simply
// ignored (typing is debounced, so it should never approach the rate cap).
func (s *Server) handleTypingFrame(ctx context.Context, sess *session, f *clientFrame) {
	if s.signal == nil {
		return
	}
	if !sess.rtcRate.Allow(time.Now()) {
		return
	}
	if f.ToUserID == "" || f.ToUserID == sess.claims.Load().UserID {
		return
	}
	if f.State != "start" && f.State != "stop" {
		return
	}
	if !f.relayFieldsOK() {
		return
	}
	_ = s.signal.Forward(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID, signal.Frame{
		Type:           "typing",
		ConversationID: f.ConversationID,
		State:          f.State,
	})
}

// callFrameFor builds the frame forwarded to the peer. Only the discriminant,
// callId and media are copied off the client frame; the caller's NAME comes
// from the verified JWT claims (clientFrame has no fromName field), so a peer
// can never ring someone under a borrowed name. The callee needs it because the
// ring screen has no other way to say who is calling.
func callFrameFor(sess *session, f *clientFrame) signal.Frame {
	return signal.Frame{
		Type:     f.Type,
		CallID:   f.CallID,
		Media:    f.Media,
		FromName: sess.claims.Load().Username,
	}
}

// handleCallFrame relays a 1:1 call lifecycle frame (invite/accept/decline/
// cancel/end) to the peer over the same signaling path as rtc.*. The media SDP
// and ICE candidates ride the existing rtc.offer/answer/ice frames (offerId ==
// callId). Only a call.invite to an offline / cross-org / blocked peer echoes
// back a peer.unreachable (reusing the rtc frame with offerId == callId) so
// the caller stops ringing; the rest are best-effort.
//
// call.invite alone also runs the block check (P0-A): a caller who has
// blocked, or been blocked by, the target must never have their ring
// forwarded. accept/decline/cancel/end need no check of their own — they only
// exist in response to an invite that already had to pass this gate, and the
// high-frequency rtc.offer/answer/ice frames that carry the actual media
// negotiation are deliberately left out of scope (see
// signal.Dispatcher.CallInviteAllowed's doc comment for why a per-frame check
// there would be too expensive).
func (s *Server) handleCallFrame(ctx context.Context, conn *hub.Conn, sess *session, f *clientFrame) {
	if s.signal == nil {
		return
	}
	if !sess.rtcRate.Allow(time.Now()) {
		return
	}
	if f.ToUserID == "" || f.ToUserID == sess.claims.Load().UserID || f.CallID == "" {
		return
	}
	if !f.relayFieldsOK() {
		return
	}

	if f.Type == "call.invite" {
		allowed, err := s.signal.CallInviteAllowed(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID)
		if err != nil {
			s.log.Warn("call block check failed", "from", sess.claims.Load().UserID, "to", f.ToUserID, "err", err)
		}
		if err != nil || !allowed {
			// Same "offline" reason a genuinely unreachable peer gets below —
			// a blocked caller must learn nothing from this failure beyond
			// "the call did not go through."
			if raw, uerr := signal.UnreachableFrame(f.CallID, "offline"); uerr == nil {
				select {
				case conn.Send <- raw:
				default:
					conn.Close()
				}
			}
			return
		}
	}

	delivered := s.signal.Forward(ctx, sess.claims.Load().OrgID, sess.claims.Load().UserID, f.ToUserID, callFrameFor(sess, f))
	if !delivered && f.Type == "call.invite" {
		if raw, err := signal.UnreachableFrame(f.CallID, "offline"); err == nil {
			select {
			case conn.Send <- raw:
			default:
				conn.Close()
			}
		}
	}
}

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

// offlineAfterGrace withdraws userID from orgID's online set, and announces
// presence.offline, once the person has stayed without any connection for the
// grace period (see offlineGrace). The check-and-remove is atomic in the store,
// so a user who reconnected in the meantime is left online and nothing is sent.
func (s *Server) offlineAfterGrace(orgID, userID string) {
	s.offline.run(orgID+"|"+userID, func() {
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		becameOffline, err := s.store.RemoveOrgPresenceIfLast(ctx, orgID, userID)
		if err != nil {
			s.log.Error("remove org presence failed", "err", err, "org", orgID)
			return
		}
		// Broadcast presence.offline ONLY on the present→absent transition
		// (last socket closed across all nodes).
		if !becameOffline {
			wsmetrics.PresenceOfflineTotal.WithLabelValues(wsmetrics.PresenceOfflineSuppressed).Inc()
			return
		}
		wsmetrics.PresenceOfflineTotal.WithLabelValues(wsmetrics.PresenceOfflineBroadcast).Inc()
		if s.presence != nil {
			s.presence.Offline(ctx, orgID, userID)
		}
	})
}

// GracefulShutdown is what a stopping process calls: settle deferred
// presence.offline decisions, close every socket, WAIT for each connection's
// cleanup to withdraw its presence (bounded by ctx), and only then stop the
// presence batcher so the last transitions are flushed. Before this the process
// could exit while those cleanups were still queued, leaving users shown online
// until the 120 s stale cutoff, and with the batcher already stopped every late
// cleanup took the immediate O(N) path.
func (s *Server) GracefulShutdown(ctx context.Context) {
	s.offline.stop()
	s.hub.CloseAll()
	for s.activeConns.Load() > 0 {
		select {
		case <-ctx.Done():
			s.log.Warn("shutdown: connections still cleaning up", "open", s.activeConns.Load())
			if s.presence != nil {
				s.presence.Stop()
			}
			return
		case <-time.After(10 * time.Millisecond):
		}
	}
	if s.presence != nil {
		s.presence.Stop()
	}
}

// BeginShutdown settles every deferred presence.offline immediately and makes
// later ones immediate, so a stopping process leaves no user shown online.
func (s *Server) BeginShutdown() {
	s.offline.stop()
	// Their presence.offline events were just queued; deliver them now.
	if s.presence != nil {
		s.presence.Stop()
	}
}

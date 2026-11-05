package server

import (
	"context"
	"net/http"
	"time"

	"github.com/coder/websocket"

	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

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
			// The token may be unexpired and still stale: the holder's role,
			// standing or ownership can have changed since it was minted.
			// The authz:changed announcement closes the socket at once; this is
			// the backstop for an announcement missed during a Redis blip, and
			// the place an administrator's socket is dropped (fail closed) when
			// Redis cannot vouch for it.
			if aerr := s.verifier.CheckAuthz(ctx, claims, http.MethodGet); aerr != nil {
				s.log.Info("ws closing: authorization", "user", claims.UserID, "conn", conn.ConnID, "reason", aerr.Error())
				wsmetrics.AuthzClosesTotal.WithLabelValues(aerr.Error()).Inc()
				_ = ws.Close(websocket.StatusPolicyViolation, "authorization changed")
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

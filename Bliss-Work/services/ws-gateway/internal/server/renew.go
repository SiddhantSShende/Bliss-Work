package server

import (
	"context"
	"errors"
	"net/http"
	"time"

	"github.com/coder/websocket"

	"github.com/task-board/shared-authzver"
	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/hub"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
)

// ── Token renewal ────────────────────────────────────────────────────────────
//
// The access token is verified at the handshake and again on every ping tick,
// and a socket whose token has expired is closed (writeLoop). With a 300 s token
// lifetime that used to end every socket within five minutes, because the only
// way a client ever learned it should renew was `token.refresh.required`, and
// the only thing that sent that frame was a FAILED renewal — a circle nothing
// could enter. Each forced close cost a reconnect, a presence offline→online
// flap for the whole org, a replay and a REST resync.
//
// The protocol is now:
//
//	server → client  token.refresh.required      shortly before expiry (this file)
//	client → server  auth.renew {token}          a fresh access token
//	server → client  auth.renewed {expiresAt}    accepted; the socket stays up
//	server → client  auth.renew_failed {reason}  refused; the client recovers
//
// One mechanism, driven by the server's own clock, so no client needs a timer
// and clients that predate the success/failure frames still renew (they already
// answer token.refresh.required).

// maxRenewNudges bounds how many times one expiry is announced. Nudges ride the
// ping tick (every pingInterval), so three cover the lead window with room for a
// client whose first refresh attempt failed; after that the existing expiry
// check closes the socket, exactly as it did before renewal existed.
const maxRenewNudges = 3

// Failure reasons carried by auth.renew_failed. Stable wire values.
const (
	renewInvalid          = "invalid"
	renewIdentityMismatch = "identity_mismatch"
	renewSessionMismatch  = "session_mismatch"
	renewAuthz            = "authorization_changed"
)

// renewNudge tracks the renewal requests sent for one token expiry. It is owned
// by writeLoop's goroutine alone, so it needs no lock.
type renewNudge struct {
	exp  time.Time
	sent int
}

// due reports whether a renewal request should be sent now, and records it.
//
// Keyed on the expiry instant: a successful renewal installs a token with a
// later expiry, which resets the count, so the next lifetime gets its own
// requests without any explicit signal from the renewal path.
func (n *renewNudge) due(now, exp time.Time, lead time.Duration) bool {
	if lead <= 0 {
		return false
	}
	if !exp.Equal(n.exp) {
		n.exp, n.sent = exp, 0
	}
	if n.sent >= maxRenewNudges {
		return false
	}
	if now.Before(exp.Add(-lead)) || !now.Before(exp) {
		return false
	}
	n.sent++
	return true
}

// effectiveRenewLead floors a configured lead at two ping intervals. The request
// can only be sent on a ping tick, so a smaller lead could be missed entirely.
// Zero stays zero: that is how renewal is switched off.
func effectiveRenewLead(lead time.Duration) time.Duration {
	if lead <= 0 {
		return 0
	}
	if min := 2 * pingInterval; lead < min {
		return min
	}
	return lead
}

var renewRequiredFrame = []byte(`{"type":"token.refresh.required"}`)

// requestRenewal writes the renewal request straight to the socket. Called only
// from writeLoop, which is the single writer, so it may write directly instead
// of going through the outbound buffer (where a full buffer would shed the
// socket for want of a 33-byte control frame).
func requestRenewal(ctx context.Context, ws *websocket.Conn) error {
	wctx, cancel := context.WithTimeout(ctx, writeTimeout)
	defer cancel()
	if err := ws.Write(wctx, websocket.MessageText, renewRequiredFrame); err != nil {
		return err
	}
	wsmetrics.TokenRenewRequestsTotal.Inc()
	return nil
}

// handleAuthRenew validates a client-supplied replacement token and, if it is
// acceptable, swaps it in WITHOUT touching the socket: no close, no presence
// reset, no replay. Every outcome is reported to the client explicitly.
//
// What makes a replacement acceptable:
//   - it verifies (signature, issuer, expiry) exactly as a handshake token does;
//   - it names the SAME user — a socket never changes identity; and
//   - it belongs to the SAME session (refresh-token family) when the socket was
//     opened by one. Otherwise a token from a different login could adopt a
//     socket whose own session was later revoked, and the session-scoped revoke
//     (internal/revoke) would no longer find it.
//
// Identity and session mismatches are not recoverable by trying again, so they
// also close the socket; the client's ordinary reconnect then authenticates from
// scratch.
func (s *Server) handleAuthRenew(ctx context.Context, conn *hub.Conn, sess *session, token string) {
	newClaims, err := s.verifier.VerifyFor(ctx, token, http.MethodGet)
	if err != nil {
		s.log.Warn("auth.renew rejected", "err", err)
		if errors.Is(err, authzver.ErrStale) || errors.Is(err, authzver.ErrUnavailable) {
			// The holder's authorization changed (or cannot be vouched for): this
			// socket must not continue under the old claims. Close it; the
			// client's reconnect authenticates from scratch with a fresh token.
			s.rejectRenewAndClose(conn, renewAuthz, "authorization changed")
			return
		}
		wsmetrics.TokenRenewalsTotal.WithLabelValues(renewInvalid).Inc()
		s.enqueueJSON(conn, renewFailedFrame(renewInvalid))
		return
	}
	oldClaims := sess.claims.Load()
	if newClaims.UserID != oldClaims.UserID {
		s.log.Warn("auth.renew identity mismatch", "old", oldClaims.UserID, "new", newClaims.UserID)
		s.rejectRenewAndClose(conn, renewIdentityMismatch, "identity mismatch")
		return
	}
	if conn.SessionID != "" && newClaims.SessionID != conn.SessionID {
		s.log.Warn("auth.renew session mismatch", "user", oldClaims.UserID)
		s.rejectRenewAndClose(conn, renewSessionMismatch, "session mismatch")
		return
	}
	// A renewal exists to EXTEND the session. A token that expires earlier than the
	// one already held would shorten it, and — because its membership list is older
	// — roll membership (and, via reconcilePresence, presence) back. Refuse it the
	// way any token that does not do the job is refused; the client refreshes and
	// tries once more. (An equal expiry is the same token sent twice: harmless.)
	if newClaims.Expiry.Before(oldClaims.Expiry) {
		s.log.Warn("auth.renew would shorten the session", "user", oldClaims.UserID)
		wsmetrics.TokenRenewalsTotal.WithLabelValues(renewInvalid).Inc()
		s.enqueueJSON(conn, renewFailedFrame(renewInvalid))
		return
	}
	// Presence first (it only reacts to a membership delta), then the atomic
	// pointer swap that every other goroutine reads claims through.
	s.reconcilePresence(ctx, conn, oldClaims.Memberships, newClaims.Memberships)
	sess.claims.Store(newClaims)
	conn.AuthzVersion.Store(newClaims.AuthzVersion)
	wsmetrics.TokenRenewalsTotal.WithLabelValues("success").Inc()
	s.log.Debug("auth.renew accepted", "user", newClaims.UserID)
	s.enqueueJSON(conn, map[string]any{"type": "auth.renewed", "expiresAt": newClaims.Expiry.Unix()})
}

func (s *Server) rejectRenewAndClose(conn *hub.Conn, reason, closeReason string) {
	wsmetrics.TokenRenewalsTotal.WithLabelValues(reason).Inc()
	s.enqueueJSON(conn, renewFailedFrame(reason))
	conn.CloseWithReason(closeReason)
}

func renewFailedFrame(reason string) map[string]string {
	return map[string]string{"type": "auth.renew_failed", "reason": reason}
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

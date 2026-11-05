package server

import (
	"net/http"

	"github.com/coder/websocket"

	"github.com/task-board/ws-gateway/internal/safego"
)

func (s *Server) handleWS(w http.ResponseWriter, r *http.Request) {
	// Origin is checked first, before any auth/business logic runs and
	// before the connection is upgraded — fail closed on a disallowed,
	// malformed, or missing Origin. This is an additional layer on top of
	// (not a replacement for) the JWT check below: a stolen/forwarded token
	// played from a non-allowlisted web origin is still rejected here, and a
	// same-origin request still needs a valid token to proceed past it. See
	// isAllowedOrigin for the exact-match policy and the documented Electron
	// carve-out.
	origin := r.Header.Get("Origin")
	if !isAllowedOrigin(s.cfg, origin) {
		s.log.Warn("ws origin rejected", "origin", origin)
		http.Error(w, "forbidden", http.StatusForbidden)
		return
	}

	token := extractToken(r)
	claims, err := s.verifier.VerifyFor(r.Context(), token, http.MethodGet)
	if err != nil {
		s.log.Warn("ws auth rejected", "err", err)
		http.Error(w, http.StatusText(authzStatus(err)), authzStatus(err))
		return
	}

	c, err := websocket.Accept(newSmallBufHijacker(w, smallBufHijackSize), r, &websocket.AcceptOptions{
		// isAllowedOrigin above already enforces the exact allowlist (web
		// origin, localhost in non-prod, and the Electron null/file/app
		// carve-out) before this point is ever reached, so the library's own
		// same-origin check — which doesn't know about Electron's origins —
		// would only reject connections this handler has already approved.
		// InsecureSkipVerify here means "skip the library's redundant check",
		// not "skip Origin validation": that validation already happened.
		InsecureSkipVerify: true,
	})
	if err != nil {
		s.log.Warn("ws accept failed", "err", err)
		return
	}

	// Detach the websocket's lifecycle from this HTTP handler goroutine. Once
	// Accept succeeds, net/http has already fully relinquished the connection
	// (see net/http's own post-handler check: `if c.hijacked() { ... return }`
	// runs the same way whether ServeHTTP returns now or hours from now), so
	// nothing about the hijack itself depends on handleWS staying parked.
	//
	// Deliberately NOT r.Context(): net/http's documented contract cancels it
	// the instant ServeHTTP returns, which happens immediately below — using
	// it here would tear the just-established socket down within moments of
	// connecting. s.rootCtx is the server's own process-lifecycle context
	// instead, which nothing about a single request's completion touches.
	//
	// Letting handleWS return here — rather than continuing to block inside
	// serveConn as before — is what allows this goroutine's stack (and the
	// *http.Request/Header/net-http-internal object graph reachable only
	// through it) to be reclaimed instead of staying parked for the
	// connection's entire life; readLoop now runs on a freshly spawned
	// goroutine instead.
	safego.Go(s.log, "server.serveConn", func() { s.serveConn(s.rootCtx, c, claims) })
}

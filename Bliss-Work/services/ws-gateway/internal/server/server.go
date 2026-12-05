package server

import (
	"context"
	"crypto/ed25519"
	"errors"
	"log/slog"
	"net/http"
	"sync/atomic"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promhttp"

	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/delivery"
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/hydrate"
	// Aliased: this package's request middleware is itself called `metrics`
	// (see metrics.go), so the bare package name would collide with it.
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/presence"
	"github.com/task-board/ws-gateway/internal/push"
	"github.com/task-board/ws-gateway/internal/signal"
	"github.com/task-board/ws-gateway/internal/store"
	"github.com/task-board/ws-gateway/internal/wsticket"
)

// Server wires HTTP + websocket handling.
type Server struct {
	// activeConns counts connections inside serveConn (see GracefulShutdown).
	activeConns atomic.Int64

	cfg        Config
	verifier   *auth.Verifier
	hub        *hub.Hub
	store      *store.Store
	dispatcher *delivery.Dispatcher
	hydrator   *hydrate.Hydrator
	signal     *signal.Dispatcher
	presence   *presence.Broadcaster
	nodeID     string
	log        *slog.Logger
	// rootCtx is the process's own lifecycle context (cancelled on
	// SIGINT/SIGTERM — see cmd/ws-gateway/main.go), used as the parent for a
	// websocket connection's context once it has been detached from the
	// originating HTTP request (see handleWS). It is NOT the shutdown
	// mechanism for open connections — hub.CloseAll() (called before
	// httpServer.Shutdown in main.go) already force-closes every connection
	// directly via hub.Conn.Done, independent of this context. rootCtx is
	// wired in anyway so a connection's context reflects the server's actual
	// lifecycle rather than an unrelated one, and so any future code that
	// reasonably expects ctx.Done() to fire on shutdown is not surprised.
	rootCtx context.Context
	// pushVerifyKeys maps a push.Caller* role to its public key, built once
	// in New from cfg.PushVerifyKeyDeliverySvc/PushVerifyKeyGatewayPeer. A
	// role missing here (unset or unparseable at startup) has no signed path
	// available; its pushes are accepted only if PushAllowLegacy is set.
	pushVerifyKeys map[string]ed25519.PublicKey
	// pushReplay makes each signed push token single-use (see push.ReplayGuard).
	pushReplay *push.ReplayGuard
	// offline defers the per-person presence.offline decision (offlineGrace).
	offline *offlineGrace
	// helloBudget limits hellos per user across all of that user's connections.
	helloBudget *userBudget

	// WebSocket tickets (see handle_wsticket.go / WS_TICKET_FINAL_DESIGN.md).
	// tickets is nil until EnableTickets is called with keys configured;
	// rejectQueryToken is the zero value (false = legacy ?token= allowed) so
	// every existing construction of Server keeps today's behaviour.
	tickets          *wsticket.Service
	ticketCfg        wsticket.Config
	rejectQueryToken bool
}

// Config holds server dependencies.
type Config struct {
	WebOrigin string
	// Connection caps enforced at upgrade time (see hub.Add). 0 = unlimited.
	MaxConnections  int
	MaxConnsPerUser int
	// TokenRenewLead is how long before token expiry the connection asks its
	// client to renew (see config.Config.TokenRenewLead). 0 = never ask.
	TokenRenewLead time.Duration
	// WSGatewayInternalToken authorizes the routed-delivery push endpoint (see
	// push.go) — this service's OWN secret (WS_GATEWAY_INTERNAL_TOKEN), not
	// shared with any other service's callees. Empty disables the endpoint
	// entirely — it answers 401 to everything — which is the correct posture
	// for a deployment not using routed delivery.
	WSGatewayInternalToken string
	// PushVerifyKeyDeliverySvc / PushVerifyKeyGatewayPeer are the public
	// halves of each role's push-signing keypair, base64 — see
	// internal/push/svcjwt.go. Either or both may be empty; a role with no key
	// can push only while PushAllowLegacy is set.
	PushVerifyKeyDeliverySvc string
	PushVerifyKeyGatewayPeer string
	// PushAllowLegacy re-enables the deprecated unsigned push form (shared token
	// plus a self-asserted X-Internal-Caller) for roles with no verify key. Off
	// by default: without it an unsigned push is rejected.
	PushAllowLegacy bool
	// PresenceOfflineGrace is how long a person with no remaining connection is
	// still shown online before presence.offline is sent (0 = immediately).
	PresenceOfflineGrace time.Duration
}

// New constructs a Server. dispatcher / hyd / sig may be nil in tests; in
// production they are driven by cmd/ws-gateway/main.go. rootCtx is the
// process's lifecycle context (see the Server.rootCtx field doc) — pass
// context.Background() in tests that don't exercise shutdown.
func New(
	cfg Config,
	v *auth.Verifier,
	h *hub.Hub,
	st *store.Store,
	d *delivery.Dispatcher,
	hyd *hydrate.Hydrator,
	sig *signal.Dispatcher,
	pres *presence.Broadcaster,
	nodeID string,
	log *slog.Logger,
	rootCtx context.Context,
) *Server {
	wsmetrics.TokenRenewLeadSeconds.Set(effectiveRenewLead(cfg.TokenRenewLead).Seconds())
	return &Server{
		cfg: cfg, verifier: v, hub: h, store: st, dispatcher: d, hydrator: hyd,
		signal: sig, presence: pres, nodeID: nodeID, log: log, rootCtx: rootCtx,
		pushVerifyKeys: buildPushVerifyKeys(cfg, log),
		pushReplay:     push.NewReplayGuard(push.DefaultReplayGuardSize),
		offline:        newOfflineGrace(cfg.PresenceOfflineGrace),
		helloBudget:    newUserBudget(userHelloPerSec, userHelloBurst, 10*time.Minute, 50_000),
	}
}

// buildPushVerifyKeys parses the configured public keys for the signed
// /internal/push path, logging any role whose key is unparseable. A role with
// no entry here has no signed path and, unless PushAllowLegacy is set, cannot
// push at all: a bad key fails closed for that role, it does not fall open.
func buildPushVerifyKeys(cfg Config, log *slog.Logger) map[string]ed25519.PublicKey {
	keys := map[string]ed25519.PublicKey{}
	add := func(role, b64 string) {
		if b64 == "" {
			return
		}
		pub, err := push.ParseEd25519PublicKey(b64)
		if err != nil {
			if log != nil {
				log.Error("push: verify key misconfigured; signed path unavailable for this role", "role", role, "err", err)
			}
			return
		}
		keys[role] = pub
	}
	add(push.CallerDeliverySvc, cfg.PushVerifyKeyDeliverySvc)
	add(push.CallerGatewayPeer, cfg.PushVerifyKeyGatewayPeer)
	return keys
}

// Handler returns the root HTTP mux. Order of wrappers (outermost first):
//
//	requestID  → tag every response with X-Request-Id
//	recoverer  → catch panics on non-websocket routes (stdlib has no Recoverer)
//	cors       → echo credentialed CORS for browser + Electron
//	metrics    → record Prometheus request counters/durations (skips /metrics)
//	mux        → routes
//
// /metrics is served by promhttp and scraped unauthenticated. The metrics
// middleware guards on path "/metrics" so it never instruments the scrape
// endpoint itself, and Prometheus has no auth/ratelimit applied here.
func (s *Server) Handler() http.Handler {
	// ws_connections reflects the live socket count on this node, read from the
	// hub at scrape time via a func gauge — no background goroutine, no risk of
	// drift if a Remove path is ever missed. Register (not MustRegister) so a
	// repeat Handler() call (e.g. in tests) tolerates AlreadyRegisteredError
	// instead of panicking.
	gauge := prometheus.NewGaugeFunc(
		prometheus.GaugeOpts{
			Name: "ws_connections",
			Help: "Number of websocket connections currently registered on this node.",
		},
		func() float64 { return float64(s.hub.Count()) },
	)
	if err := prometheus.Register(gauge); err != nil {
		var already prometheus.AlreadyRegisteredError
		if !errors.As(err, &already) {
			s.log.Warn("ws_connections gauge registration failed", "err", err)
		}
	}

	mux := http.NewServeMux()
	mux.HandleFunc("/healthz", s.handleHealthz)
	mux.HandleFunc("/readyz", s.handleReadyz)
	mux.HandleFunc("/ws", s.handleWS)
	mux.HandleFunc("/ws-ticket", s.handleWSTicket)
	mux.HandleFunc("/presence", s.handlePresence)
	// The bounded form: "are these N users online" rather than "who in my org
	// is online". Additive — /presence stays until clients have moved.
	mux.HandleFunc("/presence/query", s.handlePresenceQuery)
	mux.HandleFunc("/turn-credentials", s.handleTurnCredentials)
	// Routed fan-out delivery, authorized by the shared internal token rather
	// than a user JWT. MUST NOT be reachable from the public edge — the
	// Caddyfile only proxies the browser-facing routes, and this is not one.
	mux.HandleFunc(push.Path, s.handlePush)
	mux.Handle("/metrics", promhttp.Handler())
	return requestID(securityHeaders(recoverer(s.log)(s.cors(metrics(mux)))))
}


package main

import (
	"context"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/google/uuid"
	"go.opentelemetry.io/contrib/instrumentation/net/http/otelhttp"

	"github.com/task-board/shared-kafkaauth"
	"github.com/task-board/ws-gateway/internal/auth"
	"github.com/task-board/ws-gateway/internal/blocklist"
	"github.com/task-board/ws-gateway/internal/config"
	"github.com/task-board/ws-gateway/internal/delivery"
	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/fanout"
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/hydrate"
	"github.com/task-board/ws-gateway/internal/presence"
	"github.com/task-board/ws-gateway/internal/push"
	wsmetrics "github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/revoke"
	"github.com/task-board/ws-gateway/internal/safego"
	"github.com/task-board/ws-gateway/internal/server"
	rtcsignal "github.com/task-board/ws-gateway/internal/signal"
	"github.com/task-board/ws-gateway/internal/store"
	"github.com/task-board/ws-gateway/internal/tracing"
	"github.com/task-board/ws-gateway/internal/wsticket"
)

func main() {
	cfg := config.Load()
	log := setupLogging(cfg)

	nodeID := uuid.NewString()
	log.Info("ws-gateway starting", "node", nodeID, "port", cfg.Port)

	rootCtx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	// Optional distributed tracing — only active when OTEL_EXPORTER_OTLP_ENDPOINT
	// is set; otherwise Init is a no-op and the service runs exactly as before.
	traceShutdown, err := tracing.Init(rootCtx, "ws-gateway", log)
	if err != nil {
		log.Warn("tracing init failed; continuing without tracing", "err", err)
	}
	defer func() {
		shutdownCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if err := traceShutdown(shutdownCtx); err != nil {
			log.Warn("tracing shutdown failed", "err", err)
		}
	}()

	st, err := store.New(cfg.RedisURL)
	if err != nil {
		log.Error("redis init failed", "err", err)
		os.Exit(1)
	}
	defer func() { _ = st.Close() }()

	// Best-effort connectivity probe (do not block boot indefinitely).
	pingCtx, pc := context.WithTimeout(rootCtx, 5*time.Second)
	if err := st.Ping(pingCtx); err != nil {
		log.Warn("redis ping failed at startup", "err", err)
	}
	pc()

	// No startup presence purge.
	//
	// There used to be one here, deleting every `presence:*` key, because
	// presence entries were removed only by a deferred call on the socket's
	// goroutine and a crashed node therefore left its users online forever.
	// That sweep was global, so it only worked while there was exactly one
	// gateway — a second replica booting would have logged out everyone
	// connected to the first, which is why the gateway could not be scaled.
	//
	// Presence now ages out on its own (see internal/store: heartbeat-scored
	// ZSETs, reaped on read), so there is nothing stale to clear and nothing
	// global to clear it with.

	verifier, err := auth.NewVerifier(rootCtx, cfg.JWKSURL, cfg.JWTIssuer)
	if err != nil {
		log.Error("jwks verifier init failed", "err", err)
		os.Exit(1)
	}

	h := hub.New()

	// This node's entire authority over its own /internal/push endpoint: holding
	// it lets a caller deliver an arbitrary payload to any connected user (see
	// internal/server/push.go). Refusing to start without one is better than
	// running with an empty token that internalauth.Matches fails closed on for
	// every caller (delivery-svc's pushes, and any cross-node push from a peer
	// gateway) while looking healthy — the same guard cmd/delivery-svc applies to
	// its own copy of this token.
	if cfg.WSGatewayInternalToken == "" {
		log.Error("WS_GATEWAY_INTERNAL_TOKEN is required — it authorizes callers of /internal/push")
		os.Exit(1)
	}

	// ── Addressability ───────────────────────────────────────────────────────
	//
	// Registered REGARDLESS of the fan-out mode below, and that is the point:
	// the registry is how any other process reaches this pod's sockets, and RTC
	// signalling and presence now depend on it whether or not event fan-out is
	// routed. Gating it on WS_FANOUT_MODE would leave a broadcast-mode fleet
	// unable to route a call between two users on different pods.
	//
	// Without an advertise address a node is reachable by nothing. That is
	// harmless on a single gateway — every socket is local, so nothing ever has
	// to cross — and silently breaks cross-node calls on a fleet. So it warns
	// rather than failing: refusing to start would take down the single-node
	// case, which is the common one and is correct as it stands.
	// The TRANSPORT, not the raw client: Fanout addresses nodes by node id and
	// HTTPTransport is what turns one into a URL via the registry. Handing it the
	// bare *push.Client used to compile — the signatures matched — and then posted
	// every cross-node delivery to "<node-id>/internal/push", so RTC signalling and
	// presence never crossed a pod boundary. See push.Client.SendTo.
	peerPushClient, err := push.NewClientFromConfig(cfg.WSGatewayInternalToken, push.CallerGatewayPeer, cfg.PushSigningKey)
	if err != nil {
		log.Error("push signing key misconfigured", "err", err)
		os.Exit(1)
	}
	checkPushPosture(cfg, log)
	pushTransport := push.NewHTTPTransport(peerPushClient, st)
	var nodeFanout *push.Fanout
	if cfg.AdvertiseAddr != "" {
		startNodeRegistration(rootCtx, st, nodeID, cfg.AdvertiseAddr, log)
		nodeFanout = push.NewFanout(st, h, pushTransport, nodeID, log)
		log.Info("node registered for cross-node delivery", "advertise", cfg.AdvertiseAddr)
	} else {
		log.Warn("WS_ADVERTISE_ADDR is not set — this node is not reachable by others. " +
			"Fine for a single gateway; on a fleet, RTC calls and presence between " +
			"users on different pods will not be delivered.")
	}

	// Kafka connection security, resolved once and checked BEFORE any client is
	// built. A protocol that names SASL with no credentials is a deployment
	// mistake, and the failure it would otherwise produce — a consumer that
	// never connects — reads as a broker outage rather than a config error.
	if err := kafkaauth.Validate(); err != nil {
		log.Error("kafka security config invalid", "err", err)
		os.Exit(1)
	}
	log.Info("kafka security", "protocol", kafkaauth.Protocol())
	kafkaauth.LogMaxWait(log)

	// ── How events reach this node's sockets ─────────────────────────────────
	//
	// broadcast: this pod runs its own Kafka consumer under a group id unique
	//   to itself, so it receives EVERY event on every fan-out topic and
	//   discards the ones addressed to users it does not hold. Kafka egress and
	//   replay-outbox writes therefore scale with pod count rather than with
	//   traffic, which is what caps the fleet.
	//
	// routed: no consumer here at all. delivery-svc reads the stream once and
	//   pushes this pod only its own users' events (internal/push). The pod
	//   advertises where to reach it, and stops advertising when it stops.
	//
	// Both are safe to run at once across a fleet — delivery is idempotent and
	// clients dedupe on eventId — so gateways can be flipped one at a time.
	var consumerDone chan struct{} // closed when the broadcast consumer has stopped (nil in routed mode)
	switch cfg.FanoutMode {
	case config.FanoutRouted:
		if cfg.AdvertiseAddr == "" {
			log.Error("WS_FANOUT_MODE=routed requires WS_ADVERTISE_ADDR — " +
				"delivery-svc has no other way to reach this pod")
			os.Exit(1)
		}
		// Registration already happened above, unconditionally — routed
		// delivery needs it, but so do RTC and presence in either mode.
		log.Info("fan-out mode: routed", "advertise", cfg.AdvertiseAddr)
	default:
		// The group id must be unique per node AND stable across restarts. It
		// used to be derived from nodeID, a UUID minted at process start, so
		// every restart joined as a group with no committed offset and began at
		// the tip — and because this mode is the only writer of the replay
		// outbox, everything published while the pod was down was never written
		// to anybody's catch-up buffer and no reconnect could recover it.
		//
		// An empty id would be worse than the bug: every pod would share one
		// group, Kafka would give each partition to exactly one of them, and a
		// pod would stop receiving events for users it is holding sockets for.
		// So this refuses rather than guessing.
		if cfg.BroadcastGroupID == "" {
			log.Error("broadcast fan-out needs a stable per-pod consumer group and " +
				"the hostname was unreadable — set WS_BROADCAST_GROUP_ID to something " +
				"unique per pod and stable across its restarts, or use WS_FANOUT_MODE=routed")
			os.Exit(1)
		}
		consumer := fanout.New(cfg.KafkaBrokers, cfg.BroadcastGroupID, st, h, log)
		if err := durable.AnnounceParking(log, cfg.KafkaBrokers, cfg.ParkTopic, cfg.ParkAfter); err != nil {
			os.Exit(1)
		}
		if cfg.ParkTopic != "" {
			parker := durable.NewKafkaParker(cfg.KafkaBrokers, cfg.ParkTopic)
			defer func() { _ = parker.Close() }()
			consumer.WithParker(parker, durable.ParkPolicy{RejectedAttempts: fanout.DefaultParkPolicy.RejectedAttempts, After: cfg.ParkAfter})
		}
		consumerDone = make(chan struct{})
		safego.Go(log, "ws-gateway.fanout-consumer", func() { defer close(consumerDone); consumer.Run(rootCtx) })
		log.Info("fan-out mode: broadcast (this pod consumes the entire event stream)",
			"group", cfg.BroadcastGroupID)
		if os.Getenv("WS_BROADCAST_GROUP_ID") == "" {
			// Hostname is stable for a container restart and for a pod's own
			// lifetime, which covers a crash loop. It is NOT stable across a
			// Deployment rollout, which mints new pod names — so the new pod
			// starts a new group at the tip and the deploy still skips whatever
			// was published between the old pod stopping and the new one
			// joining. Naming it here because it is invisible otherwise: no
			// error, no metric, just events that never arrive.
			log.Warn("broadcast group id derived from hostname; a Deployment rollout " +
				"changes it and the new pod will start at the tip, skipping events " +
				"published during the changeover. Set WS_BROADCAST_GROUP_ID from a " +
				"stable per-replica identity (a StatefulSet ordinal), or switch to " +
				"WS_FANOUT_MODE=routed, which reads under one shared group and has " +
				"no per-pod offset to lose.")
		}
	}

	// Session-revocation consumer: force-closes a locally-connected socket the
	// moment its session is revoked (auth-svc's /auth/sessions, /auth/members/
	// {id}/sessions). Runs UNCONDITIONALLY, independent of WS_FANOUT_MODE above
	// — which topology carries chat/task/notification events is a delivery
	// concern; enforcing a revoked session promptly is a security baseline that
	// must hold the same way in both modes. See internal/revoke's doc comment
	// for why its consumer group is per-node but NOT restart-stable, unlike the
	// broadcast fan-out consumer's.
	// Close sockets whose holder's authorization just changed (role, standing,
	// ownership, security-sensitive revocation) the moment auth-svc announces it
	// on Redis. The ping tick re-checks every socket too, so a missed
	// announcement costs at most one tick (internal/server/writeloop.go).
	safego.Go(log, "ws-gateway.authz-watch", func() {
		verifier.Guard().Watch(rootCtx, func(userID string, version int64) {
			if n := h.CloseUserBelow(userID, version); n > 0 {
				wsmetrics.AuthzAnnouncementClosesTotal.Add(float64(n))
				log.Info("closed socket(s): authorization changed", "user", userID, "version", version, "sockets", n)
			}
		})
	})

	// An organization's subscription was suspended: drop its sockets at once. The
	// ping tick (internal/server/writeloop.go) is the backstop for a missed
	// announcement, and the handshake refuses a reconnect while the flag stands.
	safego.Go(log, "ws-gateway.org-suspension-watch", func() {
		verifier.Guard().WatchOrgs(rootCtx, func(orgID string, suspended bool) {
			if !suspended {
				return
			}
			if n := h.CloseOrg(orgID); n > 0 {
				log.Info("closed socket(s): organization suspended", "org", orgID, "sockets", n)
			}
		})
	})

	// WebSocket tickets (WS_TICKET_FINAL_DESIGN.md). Invalid configuration is a
	// startup failure: a typo must never silently disable or weaken the feature.
	// No WS_TICKET_KEYS = tickets disabled (/ws-ticket answers 404).
	ticketCfg, err := wsticket.LoadConfig(os.Getenv)
	if err != nil {
		log.Error("ws ticket configuration invalid", "err", err)
		os.Exit(1)
	}
	ticketStore := wsticket.NewRedisStore(st.Client())
	if ticketCfg.Keys == nil {
		log.Error("ws tickets DISABLED: WS_TICKET_KEYS is not set; POST /ws-ticket answers 404 and clients fall back to the legacy ?token= form")
	} else {
		log.Info("ws tickets enabled",
			"active_kid", ticketCfg.Keys.ActiveKID(),
			"ttl_s", int(ticketCfg.TTL.Seconds()),
			"allow_query_token", ticketCfg.AllowQueryToken,
			"trusted_proxy_hops", ticketCfg.TrustedProxyHops)
	}

	revokeConsumer := revoke.New(cfg.KafkaBrokers, nodeID, h, log)
	if ticketCfg.Keys != nil {
		revokeConsumer.SetOnRevoke(func(_, sessionID string) {
			ctx, cancel := context.WithTimeout(rootCtx, 2*time.Second)
			defer cancel()
			if sessionID == "" {
				return
			}
			if err := ticketStore.MarkRevoked(ctx, wsticket.SIDHash(sessionID)); err != nil {
				wsmetrics.WSTicketRedisErrors.WithLabelValues("revoke_mark").Inc()
				log.Warn("ws ticket: could not mark revoked session", "err", err)
			}
		})
	}
	safego.Go(log, "ws-gateway.session-revoke-consumer", func() { revokeConsumer.Run(rootCtx) })

	// Phase 5: delivery-ack dispatcher. Batches client message.ack frames
	// per recipient over 500ms windows and POSTs to messaging-svc, which
	// emits MessageDelivered through its outbox (gateway never produces).
	dispatcher := delivery.New(cfg.MessagingBaseInternal, cfg.MessagingInternalToken, log)
	safego.Go(log, "ws-gateway.delivery-dispatcher", func() { dispatcher.Run(rootCtx) })

	// Replay hydrator: reconstructs full message.created content from the
	// compact {eventId, messageId} reference the outbox may store instead of
	// the full event (see internal/contract.TryCompact and
	// docs/architecture/REDIS_AND_SCALABILITY.md §6). Same messaging-svc internal
	// endpoint config the delivery-ack dispatcher above already uses.
	hydrator := hydrate.New(cfg.MessagingBaseInternal, cfg.MessagingInternalToken, log)

	// Blocked-pair check for call.invite (P0-A). Same messaging-svc internal
	// endpoint config the delivery-ack dispatcher above already uses — no new
	// configuration surface, just a second small client against it.
	blockChecker := blocklist.NewClient(cfg.MessagingBaseInternal, cfg.MessagingInternalToken)

	// WebRTC signaling dispatcher (rtc.offer/answer/ice/cancel). Local
	// Hub.Fanout when the peer is here; a direct push to the node that holds
	// them when they are not. No subscriber: a signalling frame is addressed to
	// one user, so there is nothing to listen for on a shared channel.
	signalDispatcher := rtcsignal.New(h, st, blockChecker, nodeFanout, log)

	// Live presence: online/offline transitions to org-mates. Recipients are
	// resolved once here and pushed to the nodes holding them, rather than
	// broadcast to every node for each of them to work out separately.
	presenceBroadcaster := presence.NewWithOptions(h, st, nodeFanout, log, presence.Options{
		BatchWindow: cfg.PresenceBatchWindow,
		SnapshotTTL: cfg.PresenceSnapshotTTL,
	})

	srv := server.New(server.Config{
		WebOrigin:                cfg.WebOrigin,
		MaxConnections:           cfg.MaxConnections,
		MaxConnsPerUser:          cfg.MaxConnsPerUser,
		TokenRenewLead:           cfg.TokenRenewLead,
		WSGatewayInternalToken:   cfg.WSGatewayInternalToken,
		PushVerifyKeyDeliverySvc: cfg.PushVerifyKeyDeliverySvc,
		PushVerifyKeyGatewayPeer: cfg.PushVerifyKeyGatewayPeer,
		PushAllowLegacy:          cfg.PushAllowLegacy,
		PresenceOfflineGrace:     cfg.PresenceOfflineGrace,
	}, verifier, h, st, dispatcher, hydrator, signalDispatcher, presenceBroadcaster, nodeID, log, rootCtx)

	srv.EnableTickets(ticketCfg, ticketStore)

	handler := tracedHandler(srv)

	httpServer := &http.Server{
		Addr:              "0.0.0.0:" + cfg.Port,
		Handler:           handler,
		ReadHeaderTimeout: 10 * time.Second,
		// Safe to set blanket ReadTimeout/WriteTimeout here even though /ws
		// shares this server with ordinary JSON routes: net/http clears both
		// deadlines on the connection the instant it's hijacked
		// (net/http.conn.hijackLocked calls rwc.SetDeadline(time.Time{}) —
		// see /usr/share/go-1.26/src/net/http/server.go:326), and
		// github.com/coder/websocket's Accept is what does that hijacking
		// here (internal/server/handlews.go). So these timeouts only ever
		// bound the pre-upgrade handshake and the small-JSON routes
		// (healthz/readyz/presence/push, all MaxBytesReader-capped at <=1MB),
		// never the long-lived socket — which manages its own read/write
		// deadlines per-frame via context.WithTimeout, independently, in
		// internal/server/writeloop.go.
		ReadTimeout:  15 * time.Second,
		WriteTimeout: 15 * time.Second,
		IdleTimeout:  60 * time.Second,
	}

	go func() {
		log.Info("http listening", "addr", httpServer.Addr)
		if err := httpServer.ListenAndServe(); err != nil && err != http.ErrServerClosed {
			log.Error("http server failed", "err", err)
			stop()
		}
	}()

	<-rootCtx.Done()
	log.Info("shutting down", "open_conns", h.Count())
	gracefulShutdown(srv, consumerDone, httpServer, log)
}

// gracefulShutdown drains active WebSockets first: closes them cleanly so
// clients reconnect to another node, rather than letting http.Shutdown block
// on long-lived sockets for the full timeout and then drop them abruptly on
// process exit. Deferred presence.offline decisions are settled first so the
// sockets closing below announce immediately instead of leaving ghosts
// behind. It then lets the fan-out consumer finish its last commits and leave
// its group — exiting under it only costs duplicates and a session-timeout
// wait, but there is no reason to take either — before shutting down HTTP.
func gracefulShutdown(srv *server.Server, consumerDone chan struct{}, httpServer *http.Server, log *slog.Logger) {
	drainCtx, dc := context.WithTimeout(context.Background(), 8*time.Second)
	srv.GracefulShutdown(drainCtx)
	dc()
	if consumerDone != nil {
		select {
		case <-consumerDone:
		case <-time.After(5 * time.Second):
			log.Warn("fan-out consumer did not stop within 5s")
		}
	}

	shutdownCtx, sc := context.WithTimeout(context.Background(), 10*time.Second)
	defer sc()
	_ = httpServer.Shutdown(shutdownCtx)
}

// setupLogging builds the process-wide structured logger from the configured
// level, falling back to info on an unparseable value, and installs it as
// slog's default so packages that log via the top-level slog functions (not
// just this one) pick it up too.
func setupLogging(cfg config.Config) *slog.Logger {
	level := slog.LevelInfo
	if err := level.UnmarshalText([]byte(cfg.LogLevel)); err != nil {
		level = slog.LevelInfo
	}
	log := slog.New(slog.NewJSONHandler(os.Stdout, &slog.HandlerOptions{Level: level}))
	slog.SetDefault(log)
	return log
}

// tracedHandler wraps the root handler with otelhttp so every request becomes
// a server span and incoming W3C tracecontext is extracted. The /ws route
// HIJACKS the connection for the WebSocket upgrade; otelhttp's ResponseWriter
// wrapper can interfere with hijacking, so /ws is routed to the raw handler
// unwrapped — preserving the working WebSocket. When tracing is disabled (no
// provider installed) otelhttp uses a no-op tracer, so this stays cheap either way.
func tracedHandler(srv *server.Server) http.Handler {
	rootHandler := srv.Handler()
	otelWrapped := otelhttp.NewHandler(rootHandler, "ws-gateway")
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/ws" {
			rootHandler.ServeHTTP(w, r)
			return
		}
		otelWrapped.ServeHTTP(w, r)
	})
}

// startNodeRegistration advertises this pod as reachable and keeps doing so.
//
// The registration carries a TTL and is refreshed on a ticker, deliberately:
// this is the same reasoning presence uses. A pod that is SIGKILLed, OOM-killed
// or evicted runs no cleanup, so anything requiring an explicit deregistration
// is wrong the first time a node dies badly. An entry that ages out on its own
// needs no such step, and the deregistration on graceful shutdown below is
// purely an optimisation that shortens the window of pushes to a drained pod.
func startNodeRegistration(
	ctx context.Context, st *store.Store, nodeID, addr string, log *slog.Logger,
) {
	register := func() {
		regCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
		defer cancel()
		if err := st.RegisterNode(regCtx, nodeID, addr); err != nil {
			// Not fatal. The entry has a TTL and the next tick retries; the
			// cost of a miss is that delivery-svc cannot route to this pod for
			// a few seconds, and those events replay from the outbox.
			log.Warn("node registration failed", "node", nodeID, "err", err)
		}
	}
	// Register before returning so the pod is routable by the time it starts
	// accepting sockets, rather than up to one tick later.
	register()

	go func() { //nolint:gosec // G118: reported here (the goroutine statement), not on the context.Background() call below — see that line's comment for why it's deliberate
		ticker := time.NewTicker(store.NodeHeartbeatInterval)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				// Best-effort: a fresh context, because ctx is already done. Deriving
				// from it (instead of context.Background()) would cancel this cleanup
				// immediately — that's the G118 finding above; it's a false positive.
				delCtx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
				if err := st.DeregisterNode(delCtx, nodeID); err != nil {
					log.Warn("node deregistration failed", "node", nodeID, "err", err)
				}
				cancel()
				return
			case <-ticker.C:
				register()
			}
		}
	}()
}

// checkPushPosture reports how /internal/push is configured and refuses to start
// a node that has been told to take part in a fleet it cannot authenticate to.
//
// A single gateway has no push callers, so it runs with no keys and an endpoint
// that rejects everything. A routed node is pushed to by delivery-svc and must
// be able to verify it; a node that advertises an address can be pushed to by
// peers, and its own cross-node pushes need a signing key. Missing keys are
// fatal only where the deployment has declared it needs them, so that adopting
// this does not take down a working single-node deployment.
func checkPushPosture(cfg config.Config, log *slog.Logger) {
	if cfg.PushAllowLegacy {
		log.Warn("push: WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH is set — unsigned internal pushes are accepted for roles without a verify key; remove it once callers sign")
	}
	if cfg.FanoutMode == config.FanoutRouted && cfg.PushVerifyKeyDeliverySvc == "" && !cfg.PushAllowLegacy {
		log.Error("WS_FANOUT_MODE=routed needs WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC — delivery-svc's pushes would all be rejected")
		os.Exit(1)
	}
	if cfg.AdvertiseAddr != "" && cfg.PushSigningKey == "" && !cfg.PushAllowLegacy {
		log.Error("push: WS_ADVERTISE_ADDR is set but WS_GATEWAY_PUSH_SIGNING_KEY is not — this node's cross-node pushes will be rejected by peers")
	}
	if cfg.PushVerifyKeyDeliverySvc == "" && cfg.PushVerifyKeyGatewayPeer == "" && !cfg.PushAllowLegacy {
		log.Info("push: no verify keys configured — /internal/push rejects every request (correct for a single gateway)")
	}
}

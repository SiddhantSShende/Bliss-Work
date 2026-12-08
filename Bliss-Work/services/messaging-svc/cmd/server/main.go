// Command server is the messaging-svc entrypoint.
package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"sync"
	"syscall"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/prometheus/client_golang/prometheus"
	"go.opentelemetry.io/contrib/instrumentation/net/http/otelhttp"

	"github.com/task-board/messaging-svc/internal/api"
	"github.com/task-board/messaging-svc/internal/auth"
	"github.com/task-board/messaging-svc/internal/blob"
	"github.com/task-board/messaging-svc/internal/config"
	"github.com/task-board/messaging-svc/internal/convert"
	"github.com/task-board/messaging-svc/internal/crypto"
	"github.com/task-board/messaging-svc/internal/extmail"
	"github.com/task-board/messaging-svc/internal/kafka"
	"github.com/task-board/messaging-svc/internal/livekit"
	"github.com/task-board/messaging-svc/internal/media"
	mw "github.com/task-board/messaging-svc/internal/middleware"
	"github.com/task-board/messaging-svc/internal/readcache"
	"github.com/task-board/messaging-svc/internal/store"
	"github.com/task-board/messaging-svc/internal/tracing"
	"github.com/task-board/shared-kafkaauth"
)

func main() {
	log := slog.New(slog.NewJSONHandler(os.Stdout, &slog.HandlerOptions{Level: slog.LevelInfo}))
	slog.SetDefault(log)

	cfg, err := config.Load()
	if err != nil {
		log.Error("config load failed", "err", err)
		os.Exit(1)
	}

	rootCtx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	// Distributed tracing. No-op unless OTEL_EXPORTER_OTLP_ENDPOINT is set; the
	// exporter is non-blocking so an unreachable collector never blocks startup.
	shutdownTracing, err := tracing.Init(rootCtx, "messaging-svc", log)
	if err != nil {
		log.Error("tracing init failed", "err", err)
		os.Exit(1)
	}
	defer func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = shutdownTracing(ctx)
	}()

	// At-rest column encryption. Built once; fails closed on misconfig (e.g.
	// DATA_KEK_PROVIDER=kms without DATA_KMS_KEY_ID).
	cryptor, err := crypto.Build(crypto.Settings{
		KEKProvider:       cfg.Data.KEKProvider,
		MasterPassphrase:  cfg.Data.MasterPassphrase,
		MasterSalt:        cfg.Data.MasterSalt,
		KEKVersion:        cfg.Data.KEKVersion,
		DEKCacheTTLSecond: cfg.Data.DEKCacheTTLSecond,
		KMSBackend:        cfg.Data.KMSBackend,
		KMSKeyID:          cfg.Data.KMSKeyID,
		VaultAddr:         cfg.Data.VaultAddr,
		VaultToken:        cfg.Data.VaultToken,
	})
	if err != nil {
		log.Error("cryptor init failed", "err", err)
		os.Exit(1)
	}

	// DB connect (retry briefly while postgres warms up).
	var st *store.Store
	for i := 0; i < 30; i++ {
		st, err = store.New(rootCtx, cfg.DatabaseURL, cryptor)
		if err == nil {
			break
		}
		log.Warn("db not ready, retrying", "attempt", i+1, "err", err)
		select {
		case <-rootCtx.Done():
			os.Exit(1)
		case <-time.After(2 * time.Second):
		}
	}
	if err != nil {
		log.Error("db connect failed", "err", err)
		os.Exit(1)
	}
	defer st.Close()

	if err := st.Migrate(rootCtx); err != nil {
		log.Error("migrations failed", "err", err)
		os.Exit(1)
	}
	log.Info("migrations applied")

	// Optional read replica. Attached AFTER migrations, deliberately: a replica
	// is read-only, so it cannot run them, and connecting to one before the
	// primary's schema is current would let a lagging replica serve reads
	// against a schema that no longer matches the code.
	//
	// A configured-but-unreachable replica is a boot failure rather than a
	// degradation. The alternative — silently falling back to the primary —
	// hides the fact that the headroom you provisioned is not being used, and
	// the first sign would be a primary under load nobody expected.
	if err := st.WithReplica(rootCtx, cfg.DatabaseReplicaURL); err != nil {
		log.Error("read replica init failed", "err", err)
		os.Exit(1)
	}
	if st.HasReplica() {
		log.Info("read replica attached; lag-tolerant reads routed off the primary")
	}

	// The read cache. Same URL, same optionality, same argument for why a bad
	// URL is fatal and an unreachable Redis is not: a typo would otherwise leave
	// every read going to Postgres forever, which looks exactly like working,
	// only slower — and slower is the entire thing this exists to fix.
	//
	// Attached to the store BEFORE any request is served. Without it the store
	// misses on every lookup and behaves precisely as it did before caching
	// existed, so there is no behavioural branch to get wrong.
	cache, cerr := readcache.New(cfg.RedisURL)
	if cerr != nil {
		log.Error("read cache redis config invalid", "err", cerr)
		os.Exit(1)
	}
	if cache != nil {
		defer func() { _ = cache.Close() }()
		pingCtx, cancelPing := context.WithTimeout(rootCtx, 5*time.Second)
		if perr := cache.Ping(pingCtx); perr != nil {
			log.Warn("read cache redis unreachable at startup; "+
				"every read goes to Postgres until it recovers", "err", perr)
		} else {
			log.Info("read cache enabled (user_projection name lookups)")
		}
		cancelPing()
	} else {
		log.Warn("REDIS_URL is not set — no read cache. Every name lookup on the " +
			"message send path goes to the Postgres primary.")
	}
	st.WithReadCache(cache)

	// Fleet-wide rate limiting. Optional, and its absence is a real difference
	// worth saying out loud: without it each pod keeps its own buckets, so a
	// caller's actual allowance is the configured one multiplied by the replica
	// count.
	//
	// A bad URL fails the boot; an unreachable Redis only warns. The two are not
	// the same mistake. A malformed URL is a typo nobody meant, and it would
	// otherwise leave the limiter silently per-pod forever — which looks exactly
	// like working. Redis being down at this instant is an outage the service
	// should survive, and the limiter is built to degrade through it.

	rateStore, err := mw.NewSharedStore(cfg.RedisURL)
	if err != nil {
		log.Error("rate limit redis config invalid", "err", err)
		os.Exit(1)
	}
	if rateStore != nil {
		defer func() { _ = rateStore.Close() }()
		pingCtx, cancelPing := context.WithTimeout(rootCtx, 5*time.Second)
		if perr := rateStore.Ping(pingCtx); perr != nil {
			log.Warn("rate limit redis unreachable at startup; "+
				"limiting is per-pod until it recovers", "err", perr)
		} else {
			log.Info("rate limits are fleet-wide (one bucket per caller across all pods)")
		}
		cancelPing()
	} else {
		log.Warn("REDIS_URL is not set — rate limits are PER POD. With N replicas a " +
			"caller's real allowance is N times the configured one.")
	}

	verifier, err := auth.NewVerifier(rootCtx, cfg.JWKSURL, cfg.JWTIssuer)
	if err != nil {
		log.Error("jwks verifier init failed", "err", err)
		os.Exit(1)
	}

	// Attachment storage — local disk or an S3-compatible bucket, per
	// MEDIA_BACKEND. Either way Open() proves it can actually write before
	// returning (a directory probe, or a bucket check), so a read-only mount or
	// a mistyped endpoint fails at boot rather than on a user's first upload.
	blobs, err := blob.Open(rootCtx, blob.Options{
		Backend: cfg.Media.Backend,
		Root:    cfg.Media.Root,
		S3: blob.S3Config{
			Endpoint:  cfg.Media.S3.Endpoint,
			Bucket:    cfg.Media.S3.Bucket,
			AccessKey: cfg.Media.S3.AccessKey,
			SecretKey: cfg.Media.S3.SecretKey,
			Region:    cfg.Media.S3.Region,
			UseSSL:    cfg.Media.S3.UseSSL,
			Prefix:    cfg.Media.S3.Prefix,
		},
	})
	if err != nil {
		log.Error("media blob store init failed", "err", err, "backend", cfg.Media.Backend)
		os.Exit(1)
	}
	log.Info("media blob store ready", "backend", cfg.Media.Backend)

	// Signer for attachment download URLs. config.Load already rejects a short
	// or missing MEDIA_URL_SECRET; this is the second, local assertion.
	signer, err := media.NewSigner(cfg.Media.URLSecret)
	if err != nil {
		log.Error("media url signer init failed", "err", err)
		os.Exit(1)
	}
	if cfg.Maps.APIKey == "" {
		log.Info("static map thumbnails disabled (MAPS_STATIC_API_KEY unset); " +
			"shared locations will render as a coordinates card")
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

	// Background workers. Each is tracked on wg so shutdown can wait for them
	// to actually stop touching st (the DB pool) before st.Close() runs via
	// the defer above — st.Close() fires the instant main() returns, and
	// without this a worker mid-query/mid-commit races its own store's
	// connection pool being torn out from under it. Same shape as
	// region-bridge's cmd/bridge/main.go, which already does this correctly.
	var wg sync.WaitGroup
	trackedGo := func(fn func(context.Context)) {
		wg.Add(1)
		go func() {
			defer wg.Done()
			fn(rootCtx)
		}()
	}

	poller := kafka.NewOutboxPoller(st, cfg.KafkaBrokers, log, kafka.OutboxOptions{
		PollInterval: cfg.OutboxPollInterval,
		Listen:       cfg.OutboxListen,
	})
	trackedGo(poller.Run)

	// Standing outbox queue state, read at scrape time like the gauge below and for
	// the same reason. oldest_pending_age is the one that matters: it rises for ANY
	// reason the queue is not draining — broker down, a dead poller; rows
	// deferred by backoff are excluded and counted separately — which no counter-rate alert can say without waiting out a window.
	// One query serves all three, memoised for a few seconds so a scrape does not
	// run it three times. -1 means the read failed.
	var (
		backlogMu   sync.Mutex
		backlogAt   time.Time
		backlogLast store.OutboxBacklog
		backlogErr  error
	)
	backlog := func() (store.OutboxBacklog, error) {
		backlogMu.Lock()
		defer backlogMu.Unlock()
		if time.Since(backlogAt) > 5*time.Second {
			ctx, cancel := context.WithTimeout(rootCtx, 2*time.Second)
			defer cancel()
			backlogLast, backlogErr = st.OutboxBacklog(ctx)
			backlogAt = time.Now()
		}
		return backlogLast, backlogErr
	}
	for _, g := range []struct {
		name, help string
		get        func(store.OutboxBacklog) float64
	}{
		{"messaging_outbox_pending", "Outbox rows waiting to be published and eligible now.",
			func(b store.OutboxBacklog) float64 { return float64(b.Pending) }},
		{"messaging_outbox_deferred", "Outbox rows on backoff after Kafka rejected them individually.",
			func(b store.OutboxBacklog) float64 { return float64(b.Deferred) }},
		{"messaging_outbox_oldest_pending_age_seconds", "Age of the oldest unpublished, non-quarantined outbox row that is eligible now, i.e. not on backoff (0 when none).",
			func(b store.OutboxBacklog) float64 { return b.OldestAgeSeconds }},
	} {
		g := g
		prometheus.MustRegister(prometheus.NewGaugeFunc(
			prometheus.GaugeOpts{Name: g.name, Help: g.help},
			func() float64 {
				b, err := backlog()
				if err != nil {
					return -1
				}
				return g.get(b)
			},
		))
	}

	// Standing quarantine backlog, read at SCRAPE time rather than tracked in a
	// counter, so a process restart does not reset it to zero and report "all
	// clear" while rows are still stuck. The counter beside it
	// (messaging_outbox_dead_lettered_total) answers "did this ever happen";
	// this answers "is it happening now", and only the second survives a deploy.
	//
	// Bounded and read-only: a count over a partial index, on a timeout, and a
	// scrape failure degrades to a missing sample rather than a stuck handler.
	prometheus.MustRegister(prometheus.NewGaugeFunc(
		prometheus.GaugeOpts{
			Name: "messaging_outbox_dead_lettered",
			Help: "Outbox rows currently quarantined as unpublishable.",
		},
		func() float64 {
			ctx, cancel := context.WithTimeout(rootCtx, 2*time.Second)
			defer cancel()
			n, err := st.DeadLetterCount(ctx)
			if err != nil {
				return -1 // distinguishable from a genuine zero
			}
			return float64(n)
		},
	))

	// pgxpool connection-pool observability. pgxpool.Stat() already tracks
	// everything here natively (AcquireDuration/EmptyAcquireCount/
	// CanceledAcquireCount are cumulative since pool creation, same shape as a
	// Counter), so this wraps Stat() in GaugeFuncs/CounterFuncs rather than
	// hooking checkout/checkin ourselves — same "read the library's own
	// counters at scrape time" pattern as the outbox/backlog gauges above.
	// EmptyAcquireCount approximates "waiting borrowers": it counts acquires
	// that found the pool empty and had to wait for a connection to free up or
	// be created.
	registerPoolMetrics := func(pool *pgxpool.Pool, name string) {
		labels := prometheus.Labels{"pool": name}
		prometheus.MustRegister(prometheus.NewGaugeFunc(
			prometheus.GaugeOpts{Name: "messaging_db_pool_acquired_conns", Help: "Connections currently checked out (in use).", ConstLabels: labels},
			func() float64 { return float64(pool.Stat().AcquiredConns()) },
		))
		prometheus.MustRegister(prometheus.NewGaugeFunc(
			prometheus.GaugeOpts{Name: "messaging_db_pool_idle_conns", Help: "Open connections sitting idle, available for immediate acquisition.", ConstLabels: labels},
			func() float64 { return float64(pool.Stat().IdleConns()) },
		))
		prometheus.MustRegister(prometheus.NewGaugeFunc(
			prometheus.GaugeOpts{Name: "messaging_db_pool_max_conns", Help: "Maximum connections this pool can hand out at once (MaxConns).", ConstLabels: labels},
			func() float64 { return float64(pool.Stat().MaxConns()) },
		))
		prometheus.MustRegister(prometheus.NewCounterFunc(
			prometheus.CounterOpts{Name: "messaging_db_pool_empty_acquire_total", Help: "Acquires that found the pool empty and had to wait for a connection (approximates pending/waiting borrowers).", ConstLabels: labels},
			func() float64 { return float64(pool.Stat().EmptyAcquireCount()) },
		))
		prometheus.MustRegister(prometheus.NewCounterFunc(
			prometheus.CounterOpts{Name: "messaging_db_pool_canceled_acquires_total", Help: "Acquires whose context was canceled/timed out while waiting for a connection.", ConstLabels: labels},
			func() float64 { return float64(pool.Stat().CanceledAcquireCount()) },
		))
		prometheus.MustRegister(prometheus.NewCounterFunc(
			prometheus.CounterOpts{Name: "messaging_db_pool_acquire_duration_seconds_total", Help: "Cumulative time every acquire has spent waiting for a connection, across the pool's lifetime. rate() over this is average acquire latency.", ConstLabels: labels},
			func() float64 { return pool.Stat().AcquireDuration().Seconds() },
		))
	}
	registerPoolMetrics(st.Pool(), "primary")
	if rp := st.ReplicaPool(); rp != nil {
		registerPoolMetrics(rp, "replica")
	}

	consumer := kafka.NewAuthConsumer(st, blobs, cfg.KafkaBrokers, log)
	trackedGo(consumer.Run)

	// Phase 2: project task.events.v1 into inbox_items so the unified inbox
	// is a single-DB read. Separate consumer group + separate dedup table.
	taskProjector := kafka.NewTaskProjectionConsumer(st, cfg.KafkaBrokers, log)
	trackedGo(taskProjector.Run)

	// Standing backlog of events a consumer parked instead of applying, read at
	// SCRAPE time for the same reason as the outbox gauge above: a counter
	// resets on restart and would report "all clear" while rows are still parked.
	// Alongside it, the reader's offset lag. -1 means the read failed.
	prometheus.MustRegister(prometheus.NewGaugeFunc(
		prometheus.GaugeOpts{
			Name:        "messaging_consumer_dead_letters",
			Help:        "Events parked in consumer_dead_letters and not yet resolved.",
			ConstLabels: prometheus.Labels{"consumer": "task_projector"},
		},
		func() float64 {
			ctx, cancel := context.WithTimeout(rootCtx, 2*time.Second)
			defer cancel()
			n, err := st.CountUnresolvedDeadLetters(ctx, "task_projector")
			if err != nil {
				return -1
			}
			return float64(n)
		},
	))
	prometheus.MustRegister(prometheus.NewGaugeFunc(
		prometheus.GaugeOpts{
			Name:        "messaging_consumer_lag",
			Help:        "Offset lag of the consumer's Kafka reader.",
			ConstLabels: prometheus.Labels{"consumer": "task_projector"},
		},
		func() float64 { return float64(taskProjector.Lag()) },
	))

	// The SFU that carries group call media. Optional: with none configured,
	// lk reports itself unconfigured and call-token requests answer 503 rather
	// than failing somewhere deep in the client. A PARTIALLY configured one is
	// a boot error, because a half-set SFU is a deployment mistake that would
	// otherwise only surface when someone tried to start a meeting.
	lk, err := livekit.New(cfg.LiveKit.APIKey, cfg.LiveKit.APISecret, cfg.LiveKit.URL,
		livekit.MinterOptions{APIURL: cfg.LiveKit.APIURL})
	if err != nil {
		log.Error("livekit config invalid", "err", err)
		os.Exit(1)
	}
	if lk.Configured() {
		log.Info("group calling enabled", "sfu", cfg.LiveKit.URL)
	} else {
		log.Warn("group calling disabled — LIVEKIT_* not set; 1:1 calls still work")
	}

	// Call recording, which is OFF unless a deployment asks for it. It needs
	// more than this service: LiveKit Egress is a separate process that reaches
	// the SFU over Redis, and without it every call would open a recording that
	// immediately failed. Hence the explicit switch rather than "on if an SFU
	// is configured" — see docs and infra/livekit.
	var recorder *livekit.Recorder
	if cfg.LiveKit.RecordingsEnabled {
		recorder, err = livekit.NewRecorder(
			cfg.LiveKit.APIKey, cfg.LiveKit.APISecret, cfg.LiveKit.URL,
			livekit.RecorderOptions{
				APIURL: cfg.LiveKit.APIURL,
				S3: func() livekit.S3Output {
					if cfg.Media.Backend != "s3" {
						return livekit.S3Output{}
					}
					scheme := "http://"
					if cfg.Media.S3.UseSSL {
						scheme = "https://"
					}
					return livekit.S3Output{
						AccessKey: cfg.Media.S3.AccessKey,
						SecretKey: cfg.Media.S3.SecretKey,
						Region:    cfg.Media.S3.Region,
						// LiveKit wants a full URL here; the blob store's own
						// config carries host:port and the flag separately.
						Endpoint: scheme + cfg.Media.S3.Endpoint,
						Bucket:   cfg.Media.S3.Bucket,
						// Recordings land under the same prefix as every other
						// object, because that is where the download route
						// looks for them.
						Prefix:         cfg.Media.S3.Prefix,
						ForcePathStyle: true,
					}
				}(),
				FileRoot: cfg.LiveKit.EgressRoot,
			})
		if err != nil {
			log.Error("recording config invalid", "err", err)
			os.Exit(1)
		}
		log.Info("call recording enabled", "backend", cfg.Media.Backend)
	}

	apiSrv := api.NewServer(st, verifier, log, blobs, signer, cfg.Media, cfg.Maps, lk).
		WithSharedRateLimits(rateStore).
		WithRecorder(recorder).
		WithCallReconnectGrace(cfg.CallReconnectGrace).
		WithPresenceReconcile(cfg.CallPresenceReconcile)
	if g := cfg.CallReconnectGrace; g > 0 && g < 2*api.CallSweepInterval {
		log.Warn("CALL_RECONNECT_GRACE_SECONDS is shorter than twice the sweep interval; "+
			"a reconnecting participant may be judged gone",
			"grace", g, "sweep_interval", api.CallSweepInterval)
	}

	// In-app previews of Office documents. Off unless CONVERTER_URL names the
	// Office Document Sandbox (services/doc-converter); without it the preview
	// route answers "unavailable" and the app offers Download instead.
	if pc := cfg.Preview; pc.ConverterURL != "" {
		apiSrv.WithPreview(convert.NewService(blobs, convert.NewClient(pc.ConverterURL, pc.RunTimeout), convert.Config{
			Wait:        pc.Wait,
			RunTimeout:  pc.RunTimeout,
			MaxOutput:   pc.MaxOutputBytes,
			MaxSheets:   pc.MaxSheetsBytes,
			MaxInFlight: pc.MaxInFlight,
			FailureTTL:  pc.FailureTTL,
		}), pc)
		log.Info("document previews enabled", "max_in_flight", pc.MaxInFlight)
	}

	// DEFERRED FEATURE — BLISSWORK EXTERNAL MAIL V2: retained, DO NOT DELETE.
	// External Mail is temporarily disabled (EXTMAIL_ENABLED=false); see
	// docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md.
	// External mailboxes (Gmail / Outlook / IMAP). Entirely absent unless
	// EXTMAIL_ENABLED: no routes, no workers, no change to existing behaviour.
	// EXTMAIL_WORKERS=false keeps the sync/send workers off this replica so a
	// dedicated worker replica (same image) can run them away from request traffic.
	// NOTE: WithExtMail must precede apiSrv.Router() below — routes are registered there.
	if cfg.ExtMail.Enabled {
		ext := extmail.Build(cfg.ExtMail, st, log, verifier.Guard().OrgSuspended)
		apiSrv.WithExtMail(ext.Service, cfg.ExtMail)
		if cfg.ExtMail.Workers {
			trackedGo(ext.Run)
		}
		log.Info("external mail enabled", "workers", cfg.ExtMail.Workers)
	}

	// Caps meeting length by the org's subscription (auth-svc is the source of truth).
	apiSrv.WithMeetingLimits(cfg.MeetingLimits)

	// Ends calls that have run past the time they were scheduled to finish.
	// Runs in EVERY replica on purpose — the sweep claims rows with FOR UPDATE
	// SKIP LOCKED, so duplicating the timer buys availability without
	// duplicating the work. See api.RunCallSweeper.
	trackedGo(apiSrv.RunCallSweeper)
	// Resolves rings nobody answered, on its own much tighter ticker than the
	// sweep above — see api.RunRingSweeper's own doc comment for why a ring
	// timeout cannot ride on callSweepInterval's thirty seconds. Same
	// every-replica reasoning applies.
	trackedGo(apiSrv.RunRingSweeper)

	// Wrap the root handler so every request is a server span and incoming W3C
	// tracecontext headers are extracted. When tracing is disabled the global
	// no-op provider makes this effectively free.
	handler := otelhttp.NewHandler(apiSrv.Router(cfg.WebOrigin), "messaging-svc")

	srv := &http.Server{
		Addr:              "0.0.0.0:" + cfg.Port,
		Handler:           handler,
		ReadHeaderTimeout: 10 * time.Second,
		// Sized for the ordinary JSON request/response that is the vast
		// majority of this API's traffic, not for the handful of large-body
		// routes (attachment upload/download, call recordings, doc previews,
		// mail attachments) — those call clearBodyDeadlines(w) to lift both
		// timeouts for themselves instead of needing a server-wide value that
		// would have to be large enough for a 100 MB transfer on a slow
		// connection and therefore useless against a slow-client DoS on every
		// other route. See api_helpers.go's clearBodyDeadlines doc comment.
		ReadTimeout:  30 * time.Second,
		WriteTimeout: 30 * time.Second,
		IdleTimeout:  60 * time.Second,
	}

	go func() {
		log.Info("messaging-svc listening", "addr", srv.Addr)
		if err := srv.ListenAndServe(); err != nil && !errors.Is(err, http.ErrServerClosed) {
			log.Error("http server failed", "err", err)
			stop()
		}
	}()

	<-rootCtx.Done()
	log.Info("shutting down")
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	_ = srv.Shutdown(shutdownCtx)

	// Stop taking HTTP traffic first (above), then let the background workers
	// finish whatever they're mid-doing against st before the deferred
	// st.Close() runs. Bounded by the same shutdownCtx rather than a second
	// timeout budget — an orchestrator that asked us to stop will SIGKILL
	// shortly regardless, so hanging here past that only delays the rollout.
	workersDone := make(chan struct{})
	go func() { wg.Wait(); close(workersDone) }()
	select {
	case <-workersDone:
		log.Info("workers stopped cleanly")
	case <-shutdownCtx.Done():
		log.Warn("workers did not stop in time; exiting anyway")
	}
}

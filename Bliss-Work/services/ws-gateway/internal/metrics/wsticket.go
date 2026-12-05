package metrics

import "github.com/prometheus/client_golang/prometheus"

// WebSocket ticket telemetry (WS_TICKET_FINAL_DESIGN.md §10). Labels are
// bounded enums only: never a user id, org id, session id, JWT, ticket, IP or
// host name. The Rust gateway exports the same names and label values.
// STATUS: source-only, never compiled.
var (
	// WSTicketMinted: result ∈ ok|disabled|forbidden|unauthorized|rate_limited|redis_error|internal.
	WSTicketMinted = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_ticket_minted_total",
		Help: "POST /ws-ticket outcomes.",
	}, []string{"result"})

	// WSTicketConsumed: result ∈ ok|invalid|expired_or_used|origin|jwt_invalid|redis_error.
	WSTicketConsumed = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_ticket_consumed_total",
		Help: "GET /ws?ticket= consumption outcomes.",
	}, []string{"result"})

	WSTicketMintSeconds = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name:    "ws_ticket_mint_seconds",
		Help:    "Latency of POST /ws-ticket handling.",
		Buckets: []float64{.001, .0025, .005, .01, .025, .05, .1, .25, .5, 1, 2.5},
	})

	// WSTicketRedisErrors: op ∈ mint|consume|revoke_check|cleanup|revoke_mark.
	WSTicketRedisErrors = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_ticket_redis_errors_total",
		Help: "Redis failures in the ticket path.",
	}, []string{"op"})

	// WSTicketRateLimited: scope ∈ ip|user|outstanding.
	WSTicketRateLimited = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_ticket_rate_limited_total",
		Help: "POST /ws-ticket requests refused by a limit.",
	}, []string{"scope"})

	// WSLegacyQueryToken counts /ws handshakes that presented the access JWT in
	// the URL. platform ∈ desktop|web_or_mobile|unknown (Origin class, never a
	// host); outcome ∈ accepted|rejected. The rollout cutoff gate.
	WSLegacyQueryToken = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "ws_legacy_query_token_total",
		Help: "WebSocket handshakes authenticated by the legacy ?token= query parameter.",
	}, []string{"platform", "outcome"})
)

func init() {
	prometheus.MustRegister(
		WSTicketMinted,
		WSTicketConsumed,
		WSTicketMintSeconds,
		WSTicketRedisErrors,
		WSTicketRateLimited,
		WSLegacyQueryToken,
	)
}

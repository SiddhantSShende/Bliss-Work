// Package metrics holds messaging-svc's domain telemetry.
//
// ── Why this is a package ────────────────────────────────────────────────────
// The HTTP request counters live in internal/middleware because they belong to
// the HTTP middleware and nothing else needs them. These belong to the outbox
// publisher, which internal/middleware must not import. A leaf package everyone
// can import is the shape that works — the same reasoning as ws-gateway's.
//
// ── What these are actually for ──────────────────────────────────────────────
// The outbox is the only path by which anything this service does becomes
// visible to the rest of the platform, and until now it was unobservable: a
// publish failure produced a log line, and a publish failure that could never
// succeed produced the same log line every 500 ms forever while every event in
// the platform queued behind it. Nothing counted, nothing alerted, and the
// symptom users saw — "messages stopped arriving" — pointed at the gateway.
//
// OutboxDeadLetteredTotal is the one to page on. It is non-zero only when an
// event a user's action produced will never reach a consumer, which is silent
// everywhere else: the write succeeded, the API returned 201, and the delivery
// simply never happens.
package metrics

import "github.com/prometheus/client_golang/prometheus"

var (
	// OutboxPublishedTotal counts rows that actually reached Kafka.
	//
	// The useful reading is its RATE against the insert rate: a publisher
	// keeping up shows the two matching, and a growing gap is the earliest
	// signal of a stalled queue — earlier than consumer lag, which cannot go up
	// until something is produced.
	OutboxPublishedTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "messaging_outbox_published_total",
		Help: "Outbox rows successfully published to Kafka.",
	})

	// OutboxDeadLetteredTotal counts rows set aside as unpublishable.
	//
	// Deliberately a counter and not a gauge: the question worth alerting on is
	// "did this EVER happen", not "how many are there now". Any increment means
	// data loss that no other signal reports.
	OutboxDeadLetteredTotal = prometheus.NewCounter(prometheus.CounterOpts{
		Name: "messaging_outbox_dead_lettered_total",
		Help: "Outbox rows quarantined as permanently unpublishable. Any increase is silent event loss.",
	})

	// ConsumerEventsSkippedTotal counts Kafka events a consumer committed past
	// WITHOUT applying them, because applying them can never succeed (reason
	// "malformed": unparseable JSON, a bad id; "permanent_db": a Postgres data
	// or constraint error). There is no dead-letter topic for these consumers,
	// so this counter plus the ERROR log line is the whole trail. Any increase
	// is an event that was dropped — a user that never reached user_projection,
	// a deactivation or org purge never applied — and is worth a page.
	ConsumerEventsSkippedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_consumer_events_skipped_total",
		Help: "Kafka events committed without being applied because they can never succeed. Any increase is a dropped event.",
	}, []string{"consumer", "reason"})

	// NOTE: the standing backlog — `messaging_outbox_dead_lettered` — is
	// deliberately NOT here. It is registered as a prometheus.GaugeFunc in
	// cmd/server, where the store is in scope, so it reads the database at
	// SCRAPE time. A counter incremented in this process cannot answer "is
	// anything stuck right now" after a restart: it would report zero while
	// rows sat quarantined. The counter above answers "did this ever happen";
	// only the gauge survives a deploy.
)

// ── Outbox publisher latency and failure shape ───────────────────────────────
//
// The standing backlog gauges (pending, deferred, oldest age) are registered in
// cmd/server as scrape-time GaugeFuncs, for the reason documented there: a counter
// resets on restart and a stuck queue must not read "all clear" afterwards.

var (
	// OutboxPublishLatencySeconds is commit → handed to Kafka, per event, on the
	// database clock (created_at → published_at). This is the server-side share of
	// message delivery latency that the polling interval governs; before wake-on-
	// commit it was uniformly distributed over 0-500 ms.
	OutboxPublishLatencySeconds = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name:    "messaging_outbox_publish_latency_seconds",
		Help:    "Time from an outbox row being created to it being published to Kafka.",
		Buckets: []float64{0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10, 30, 60},
	})

	// OutboxPublishFailuresTotal counts failed publish attempts. kind="batch" is the
	// whole call failing (broker unreachable, timeout): every row stays queued and
	// the batch is retried. kind="row" is the broker rejecting individual rows while
	// accepting the rest; a sustained row rate means a specific event Kafka will not
	// take, and it is on backoff rather than blocking the queue.
	OutboxPublishFailuresTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_outbox_publish_failures_total",
		Help: "Failed outbox publish attempts, by whether the whole call or individual rows failed.",
	}, []string{"kind"})

	// OutboxWakeupsTotal counts drains started, by what started them. A healthy
	// system is dominated by source="notify"; all "poll" means the wake-up is not
	// reaching this process and latency is back to the polling interval.
	OutboxWakeupsTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_outbox_wakeups_total",
		Help: "Outbox drains started, by trigger (notify = Postgres NOTIFY on commit, poll = safety-net timer).",
	}, []string{"source"})

	// OutboxListenerUp is 1 while this process holds its LISTEN connection.
	OutboxListenerUp = prometheus.NewGauge(prometheus.GaugeOpts{
		Name: "messaging_outbox_listener_up",
		Help: "1 when the outbox LISTEN connection is established, else 0 (publishing falls back to polling).",
	})
)

// ── Consumer retry, quarantine and wedge detection ───────────────────────────

var (
	// ConsumerRetriesTotal counts failed attempts to apply an event. `class` is
	// "infrastructure" (database/network trouble — retried for as long as it takes,
	// because the event is fine and parking it needs the same database) or "event"
	// (the event itself will not apply — retried a bounded number of times, then
	// parked in consumer_dead_letters). A sustained "event" rate is a poison event
	// being worked through; a sustained "infrastructure" rate is an outage.
	ConsumerRetriesTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_consumer_retries_total",
		Help: "Failed attempts to apply a Kafka event, by consumer and failure class.",
	}, []string{"consumer", "class"})

	// ConsumerQuarantinedTotal counts events parked in consumer_dead_letters and
	// committed past. Every increment is an event that was NOT applied and now
	// needs an operator (re-drive or resolve) — see docs/architecture/WEBSOCKET_ARCHITECTURE.md (Runbook) §10.
	ConsumerQuarantinedTotal = prometheus.NewCounterVec(prometheus.CounterOpts{
		Name: "messaging_consumer_quarantined_total",
		Help: "Kafka events parked in consumer_dead_letters instead of being applied.",
	}, []string{"consumer", "reason"})

	// ConsumerHeadEventAgeSeconds is the age (now − Kafka timestamp) of the event
	// the consumer is working on right now, updated on every attempt and reset to
	// 0 when the consumer is idle. It is the lag-AGE signal: an event stuck in
	// retries makes it climb without bound, which a plain offset-lag count cannot
	// distinguish from a busy topic.
	ConsumerHeadEventAgeSeconds = prometheus.NewGaugeVec(prometheus.GaugeOpts{
		Name: "messaging_consumer_head_event_age_seconds",
		Help: "Age of the event a consumer is currently processing (0 when idle).",
	}, []string{"consumer"})

	// ConsumerProcessSeconds is how long a consumer took to finish an event, from
	// the first attempt to the offset being safe to commit — retries included, so
	// a stuck-then-recovered event shows up in the tail rather than disappearing.
	ConsumerProcessSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_consumer_process_seconds",
		Help:    "Time a Kafka consumer took to finish an event (first attempt to commit-safe), retries included.",
		Buckets: []float64{0.001, 0.005, 0.025, 0.1, 0.5, 1, 5, 30, 120, 600},
	}, []string{"consumer"})

	// ConsumerEventAgeSeconds is now − the event's Kafka timestamp at the moment a
	// consumer finished it: how stale the data it just applied was. It is the
	// consumer-side half of end-to-end latency, and its tail is the lag AGE a
	// plain offset count cannot show.
	ConsumerEventAgeSeconds = prometheus.NewHistogramVec(prometheus.HistogramOpts{
		Name:    "messaging_consumer_event_age_seconds",
		Help:    "Age of an event (now − Kafka timestamp) when a consumer finished applying it.",
		Buckets: []float64{0.01, 0.05, 0.25, 1, 5, 30, 120, 600, 3600},
	}, []string{"consumer"})

	// DeliveryAckLatencySeconds is message creation → the recipient's device
	// acknowledging it, observed when messaging-svc records the delivery. It is
	// the first number the platform has that spans the whole send → recipient
	// path (outbox, Kafka, gateway, socket, client, ack batching, HTTP).
	DeliveryAckLatencySeconds = prometheus.NewHistogram(prometheus.HistogramOpts{
		Name:    "messaging_delivery_ack_latency_seconds",
		Help:    "Time from a message being created to its recipient's first delivery acknowledgement.",
		Buckets: []float64{0.1, 0.25, 0.5, 1, 2.5, 5, 10, 30, 60, 300, 3600},
	})
)

func init() {
	prometheus.MustRegister(OutboxPublishedTotal, OutboxDeadLetteredTotal, ConsumerEventsSkippedTotal,
		ConsumerRetriesTotal, ConsumerQuarantinedTotal, ConsumerHeadEventAgeSeconds,
		OutboxPublishLatencySeconds, OutboxPublishFailuresTotal, OutboxWakeupsTotal, OutboxListenerUp,
		ConsumerProcessSeconds, ConsumerEventAgeSeconds, DeliveryAckLatencySeconds)
}

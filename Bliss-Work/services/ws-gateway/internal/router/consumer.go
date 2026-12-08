package router

import (
	"context"
	"log/slog"
	"sync/atomic"
	"time"

	"github.com/segmentio/kafka-go"
	"go.opentelemetry.io/otel"
	semconv "go.opentelemetry.io/otel/semconv/v1.26.0"
	"go.opentelemetry.io/otel/trace"

	"github.com/task-board/shared-backoff"
	"github.com/task-board/shared-kafkaauth"
	"github.com/task-board/ws-gateway/internal/contract"
	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/tracing"
)

// ConsumerGroup is the shared group id for routed delivery.
//
// THE WHOLE POINT, in one string. The broadcast consumer uses
// "ws-gateway-<nodeId>" — a group per pod, so Kafka delivers every partition to
// every pod and each one receives the entire stream. This is a single stable
// group across every replica, so Kafka assigns each partition to exactly ONE
// consumer and the stream is read once no matter how many replicas run.
//
// Scale this service by adding replicas up to the partition count. Beyond that
// the extra replicas idle, which is the normal Kafka consumer-group property
// and the reason the topics are provisioned with room (TOPIC_PARTITIONS=12,
// NOTIFICATION_PARTITIONS=200 in production).
const ConsumerGroup = "delivery-svc"

// routeRetryPolicy paces re-attempts of an event whose routing failed on a
// transient dependency error. Capped so a Redis outage that lasts minutes is
// probed every few seconds rather than hammered, but short enough that recovery
// is noticed promptly; jittered (see shared/backoff) so every replica does not
// retry in lockstep against a recovering Redis. A var so tests can shrink it.
var routeRetryPolicy = backoff.Policy{Base: 100 * time.Millisecond, Max: 5 * time.Second}

// persistAttemptTimeout bounds one outbox-write attempt, and lookupAttemptTimeout
// one routing lookup, so a Redis that hangs rather than fails cannot park the
// consumer inside a single call.
const (
	persistAttemptTimeout = 5 * time.Second
	lookupAttemptTimeout  = 5 * time.Second
)

// routeGiveUpAfter is how long the routing lookup (who is online, and where) may
// keep failing before the event's LIVE push is abandoned. The event is already
// durable in every recipient's outbox by then, so nothing is lost — connected
// recipients simply see it on their next reconnect or resync — and the alternative
// is the whole partition standing still behind a lookup. Counted in
// ws_route_abandoned_total. A var so tests can shrink it.
var routeGiveUpAfter = 30 * time.Second

// healthyWindow is how recently an outbox write must have landed for Redis to
// count as taking writes when judging whether a failing recipient is the cause.
var healthyWindow = 3 * time.Second

// DefaultParkPolicy is used when none is configured.
var DefaultParkPolicy = durable.ParkPolicy{RejectedAttempts: 3, After: 15 * time.Minute}

// parkAttemptTimeout bounds one produce to the parked topic.
var parkAttemptTimeout = 15 * time.Second

// reader is the slice of *kafka.Reader the consumer loop uses, as an interface
// so the fetch/route/commit ordering can be tested without a broker.
type reader interface {
	FetchMessage(ctx context.Context) (kafka.Message, error)
	CommitMessages(ctx context.Context, msgs ...kafka.Message) error
	Close() error
}

// Consumer reads the fan-out topics and hands each event to a Router.
type Consumer struct {
	reader reader
	router *Router
	log    *slog.Logger

	// parker, when set, is where an owed outbox write that can never succeed is
	// made durable instead, so one recipient cannot stop the partition for ever.
	parker durable.Parker
	park   durable.ParkPolicy

	// stuckSince is when the record being retried first failed (unix nanos; 0 when
	// the consumer is not blocked on one). Read by ws_route_stuck_seconds.
	stuckSince atomic.Int64
}

// WithParker enables parking; without it a write that can never succeed is
// retried for ever (the original behaviour, kept visible by ws_route_stuck_seconds).
func (c *Consumer) WithParker(p durable.Parker, pol durable.ParkPolicy) *Consumer {
	c.parker, c.park = p, pol
	return c
}

// NewConsumer builds the shared-group reader.
func NewConsumer(brokers []string, r *Router, log *slog.Logger) *Consumer {
	reader := kafka.NewReader(readerConfig(brokers))
	return &Consumer{reader: reader, router: r, log: log, park: DefaultParkPolicy}
}

// readerConfig is the shared-group reader configuration, separate from
// NewConsumer so a test can assert the tuning without dialling a broker.
func readerConfig(brokers []string) kafka.ReaderConfig {
	return kafka.ReaderConfig{
		Brokers:     brokers,
		GroupID:     ConsumerGroup,
		GroupTopics: contract.FanoutTopics,
		MinBytes:    1,
		MaxBytes:    10e6,
		MaxWait:     kafkaauth.MaxWait(kafkaauth.DefaultMaxWait),
		// StartOffset applies only to a group with no committed offset — the
		// very first start. LastOffset means a brand-new deployment does not
		// replay the topic's whole retention into everyone's outbox; after
		// that, committed offsets take over and a restart resumes where it
		// stopped. (The broadcast consumer makes the same choice for the same
		// reason, though for it the choice recurs on every pod start.)
		StartOffset:    kafka.LastOffset,
		CommitInterval: time.Second,
		Dialer:         kafkaauth.Dialer(),
	}
}

// deliver takes one record to a finished state and reports whether its offset
// may move: true once the event is durable (in the recipients' outboxes, or for
// the few a write cannot reach, parked on the parked topic) and routed; false only
// when ctx ended first, and then the offset must not move.
//
// ── Why this stays serial ────────────────────────────────────────────────────
// The broadcast consumer decouples the durable write from live delivery and needs
// a commit watermark to do it. Here a live push needs the routing table, which is
// in the same Redis as the outbox, so a record that cannot be made durable cannot
// be pushed either; and pushes to one node must leave in event order. Processing
// records one at a time therefore costs nothing in availability, preserves that
// order, and makes the commit order trivially the log order — so no watermark is
// needed. (Commits are not a bottleneck: CommitInterval makes CommitMessages an
// enqueue.) What was missing was a bound.
//
// ── What is bounded, and what is not ─────────────────────────────────────────
//   - An outbox write that Redis REFUSES for a recipient (a wrong-typed key) is
//     parked after a few attempts. One that merely keeps failing is parked after
//     the policy's age, but only while Redis is serving other writes.
//   - During a general Redis outage the record is retried for as long as it lasts.
//     That is deliberate: the record is in Kafka, nothing can be written or routed,
//     and moving on would lose it. It is not silent — ws_route_stuck_seconds climbs
//     and ws_route_retries_total counts.
//   - The routing lookup is retried for routeGiveUpAfter, then the live push is
//     abandoned (counted). The event is already durable by then.
func (c *Consumer) deliver(ctx, msgCtx context.Context, msg kafka.Message) bool {
	// Once per event, not per attempt, so retries do not inflate it.
	metrics.FanoutEventsConsumed.Inc()
	job, ok := c.router.Prepare(msg.Value)
	if !ok {
		return true
	}
	defer c.stuckSince.Store(0)
	return c.persist(ctx, msgCtx, msg, job) && c.route(ctx, msgCtx, job)
}

// persist makes the event durable for every recipient, retrying what failed.
func (c *Consumer) persist(ctx, msgCtx context.Context, msg kafka.Message, job *Job) bool {
	started := time.Now()
	for attempt := 1; ; attempt++ {
		actx, cancel := context.WithTimeout(msgCtx, persistAttemptTimeout)
		err := c.router.Persist(actx, job)
		cancel()
		if err == nil {
			return true
		}
		if ctx.Err() != nil {
			return false
		}
		c.stuckSince.CompareAndSwap(0, started.UnixNano())
		metrics.RouteRetriesTotal.Inc()
		// Logged on the first failure and then at doubling intervals, so a long
		// outage leaves a readable trail instead of one line per probe.
		if attempt&(attempt-1) == 0 {
			c.log.Error("outbox write failed; retrying without committing the offset",
				"attempt", attempt, "type", job.Type(), "eventId", job.EventID(), "owed", job.Owed(),
				"waiting", time.Since(started).Round(time.Millisecond), "err", err)
		}
		if c.tryPark(ctx, msg, job, attempt, time.Since(started)) && job.Owed() == 0 {
			return true
		}
		if !routeRetryPolicy.Sleep(ctx.Done(), attempt) {
			return false
		}
	}
}

// tryPark parks the owed recipients the policy gives up on, reporting whether it
// parked any. A recipient leaves the owed set only after the record carrying its
// write has been durably produced.
func (c *Consumer) tryPark(ctx context.Context, msg kafka.Message, job *Job, attempts int, age time.Duration) bool {
	if c.parker == nil {
		return false
	}
	healthy := job.HadSuccess() || c.router.RecentlyWrote(healthyWindow)
	sel := c.park.Select(age, healthy, job.OwedUsers(), job.Refusals())
	if len(sel) == 0 {
		return false
	}
	reason := c.park.Reason(age, healthy)
	pctx, cancel := context.WithTimeout(ctx, parkAttemptTimeout)
	defer cancel()
	err := c.parker.Park(pctx, durable.Record{
		ParkedAt: time.Now().UTC(), Reason: reason, Attempts: attempts,
		Topic: msg.Topic, Partition: msg.Partition, Offset: msg.Offset,
		EventID: job.EventID(), Type: job.Type(), ScoreMs: job.Score(), Outbox: job.Outbox(), Recipients: sel,
	})
	if err != nil {
		if ctx.Err() != nil {
			return false // shutting down: not a parking failure
		}
		metrics.FanoutParkFailuresTotal.Inc()
		c.log.Error("parking an owed outbox write failed; it stays owed and the offset stays held",
			"type", job.Type(), "eventId", job.EventID(), "recipients", len(sel), "reason", reason, "err", err)
		return false
	}
	metrics.FanoutParkedRecipientsTotal.WithLabelValues(reason).Add(float64(len(sel)))
	c.log.Error("outbox write parked for redrive: these recipients will not see this event on reconnect until it is redriven",
		"type", job.Type(), "eventId", job.EventID(), "recipients", len(sel), "reason", reason,
		"topic", msg.Topic, "partition", msg.Partition, "offset", msg.Offset, "attempts", attempts)
	job.Parked(sel)
	return true
}

// route looks up where the recipients are and hands the pushes to the node queues.
func (c *Consumer) route(ctx, msgCtx context.Context, job *Job) bool {
	started := time.Now()
	for attempt := 1; ; attempt++ {
		actx, cancel := context.WithTimeout(msgCtx, lookupAttemptTimeout)
		err := c.router.Dispatch(actx, job)
		cancel()
		if err == nil {
			return true
		}
		if ctx.Err() != nil {
			return false
		}
		c.stuckSince.CompareAndSwap(0, started.UnixNano())
		metrics.RouteRetriesTotal.Inc()
		if time.Since(started) >= routeGiveUpAfter {
			metrics.RouteAbandonedTotal.Inc()
			c.log.Error("routing lookup kept failing; live push abandoned (the event is in the replay outbox)",
				"type", job.Type(), "eventId", job.EventID(), "after", time.Since(started).Round(time.Second), "err", err)
			return true
		}
		if attempt&(attempt-1) == 0 {
			c.log.Error("routing lookup failed; retrying without committing the offset",
				"attempt", attempt, "type", job.Type(), "eventId", job.EventID(), "err", err)
		}
		if !routeRetryPolicy.Sleep(ctx.Done(), attempt) {
			return false
		}
	}
}

// Run consumes until ctx is cancelled.
//
// ── FetchMessage + CommitMessages, not ReadMessage ───────────────────────────
// The comment here used to claim at-least-once and the code delivered the
// opposite for a ~1s window. kafka-go's ReadMessage is FetchMessage followed by
// CommitMessages, so the offset was queued for commit as part of the READ —
// before Route() had written anything to a replay outbox. With CommitInterval
// set, that commit could land while the event was still in flight, and a crash
// in that window skipped it permanently: the outbox write never happened and
// the offset said it did.
//
// Fetching and committing explicitly moves the commit after the work, which
// makes the stated posture true. A duplicate costs nothing — the outbox write
// is an idempotent ZADD of the same member and clients dedupe on eventId — and
// a gap costs a message.
func (c *Consumer) Run(ctx context.Context) {
	defer func() { _ = c.reader.Close() }()
	c.log.Info("routed delivery consumer started",
		"group", ConsumerGroup, "topics", contract.FanoutTopics)
	metrics.SetRouteStuckProbe(func() time.Duration {
		if since := c.stuckSince.Load(); since != 0 {
			return time.Since(time.Unix(0, since))
		}
		return 0
	})
	for {
		msg, err := c.reader.FetchMessage(ctx)
		if err != nil {
			if ctx.Err() != nil {
				return
			}
			metrics.StageError(metrics.StageFanoutFetch, err)
			c.log.Error("kafka read failed", "err", err)
			select {
			case <-ctx.Done():
				return
			case <-time.After(time.Second):
			}
			continue
		}
		// CONSUMER span as a child of the producer's injected trace context, so
		// a delivery can be followed from the API call that caused it all the
		// way to the push. With tracing disabled this is a no-op.
		hdrs := msg.Headers
		msgCtx := otel.GetTextMapPropagator().Extract(ctx, tracing.NewKafkaHeaderCarrier(&hdrs))
		msgCtx, span := otel.Tracer("kafka").Start(msgCtx, msg.Topic+" route",
			trace.WithSpanKind(trace.SpanKindConsumer),
			trace.WithAttributes(
				semconv.MessagingSystemKafka,
				semconv.MessagingDestinationName(msg.Topic),
				semconv.MessagingOperationName("process"),
			),
		)
		if !msg.Time.IsZero() {
			metrics.FanoutEventAgeSeconds.WithLabelValues(msg.Topic).Observe(time.Since(msg.Time).Seconds())
		}
		done := c.deliver(ctx, msgCtx, msg)
		span.End()
		if !done {
			// Shutting down mid-retry. The event is NOT processed, so its offset
			// must not move: the next start re-reads it from the committed one.
			return
		}

		// Only now is the event durable in the recipients' replay outboxes, so
		// only now may the offset move. A commit failure is logged and not
		// retried here: the next successful commit carries this offset with it,
		// and blocking the loop would stall delivery for a bookkeeping error
		// whose worst case is re-reading an event clients already dedupe.
		if err := c.reader.CommitMessages(ctx, msg); err != nil && ctx.Err() == nil {
			metrics.StageError(metrics.StageFanoutCommit, err)
			c.log.Warn("kafka commit failed; event will be re-read",
				"topic", msg.Topic, "partition", msg.Partition, "offset", msg.Offset, "err", err)
		}
	}
}

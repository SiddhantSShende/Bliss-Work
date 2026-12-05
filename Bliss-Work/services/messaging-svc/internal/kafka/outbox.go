// Package kafka contains the outbox publisher and the auth.events consumer.
package kafka

import (
	"context"
	"errors"
	"log/slog"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/segmentio/kafka-go"
	"go.opentelemetry.io/otel"
	semconv "go.opentelemetry.io/otel/semconv/v1.26.0"
	"go.opentelemetry.io/otel/trace"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
	"github.com/task-board/messaging-svc/internal/tracing"
	"github.com/task-board/shared-kafkaauth"
	"github.com/task-board/shared-workermetrics"
)

// outboxBatchSize is how many rows one drain claims and produces together.
//
// The whole batch goes to Kafka in a single WriteMessages call, so this is
// bounded by how long it is reasonable to hold the row locks — one broker round
// trip — rather than by the per-message cost it used to be bounded by.
const outboxBatchSize = 500

// maxPublishBytes is the largest single event this producer will attempt.
//
// ── Why it is stated rather than inherited ───────────────────────────────────
// kafka-go's Writer.BatchBytes defaults to 1048576 and is checked PER MESSAGE
// before anything is sent: one message over the limit makes WriteMessages
// return MessageTooLargeError and send NOTHING, so an oversized row also takes
// down the 499 healthy rows batched with it. kafka-go's own comment says the
// caller is expected to discard the offending message and retry; nothing did,
// so the poller re-claimed the same head-of-queue row every 500 ms forever and
// every event in the platform stopped behind it.
//
// Naming the number here does two things the default could not. It is now the
// SAME number the store checks against before offering a row (DrainOptions.
// MaxPayloadBytes), so an unpublishable row is quarantined deterministically
// instead of being discovered through a failed round trip. And it is explicit,
// so raising the broker's message.max.bytes is a two-line change rather than a
// silent mismatch between what we accept and what the broker takes.
//
// Kept below the Kafka default to leave room for keys, headers, and record
// framing. Oversized events are rejected before their database transaction
// commits, rather than being accepted and later quarantined.
const maxPublishBytes = events.MaxPayloadBytes

// publishTimeout bounds one Kafka write. The claim transaction (and with it the
// row locks) is held open across the write, so an unbounded wait on an
// unreachable broker would hold up to outboxBatchSize rows locked indefinitely.
// kafka-go retries internally under this deadline; when it expires the whole
// batch is rolled back and tried again on the next wake-up. A var for tests.
var publishTimeout = 10 * time.Second

// maxDrainsPerWake stops one wake-up from monopolising the poller when a large
// backlog keeps every batch full; the next wake-up or tick continues. Backlog
// clears at up to maxDrainsPerWake*outboxBatchSize rows between timer ticks.
const maxDrainsPerWake = 20

// publisher is the part of *kafka.Writer the poller uses, so a test can stand in
// for the broker without one.
type publisher interface {
	WriteMessages(ctx context.Context, msgs ...kafka.Message) error
	Close() error
}

// OutboxOptions tunes the poller. The zero value is the pre-existing behaviour:
// a 500 ms timer and no wake-up.
type OutboxOptions struct {
	// PollInterval is the safety-net timer. Every row is found by it eventually,
	// whatever happens to notifications.
	PollInterval time.Duration
	// Listen enables the Postgres NOTIFY wake-up (migration 0042). A hint only.
	Listen bool
}

// OutboxPoller publishes unpublished outbox rows to Kafka.
//
// Rows are found two ways. A Postgres NOTIFY fired by a trigger when an outbox
// INSERT commits wakes it immediately, so an event normally reaches Kafka within
// milliseconds of its transaction committing. A timer (PollInterval) also drains
// regardless, so a lost notification, a dropped LISTEN connection or a row that
// was deferred and has come due costs at most one interval. The table is always
// the record; the notification is only a hint to look at it now.
//
// Several replicas may run one: each claims a disjoint batch (FOR UPDATE SKIP
// LOCKED), so a wake-up delivered to all of them makes one publish and the others
// find nothing.
type OutboxPoller struct {
	store   *store.Store
	writer  publisher
	log     *slog.Logger
	brokers []string
	opts    OutboxOptions
	// depth feeds worker_queue_depth{worker="outbox"}; nil if registration failed.
	depth *workermetrics.PendingSampler
}

// NewOutboxPoller builds a poller with a single shared writer (topic per message).
func NewOutboxPoller(st *store.Store, brokers []string, log *slog.Logger, opts OutboxOptions) *OutboxPoller {
	w := &kafka.Writer{
		Addr: kafka.TCP(brokers...),
		// nil for a plaintext broker; kafka-go then uses its own default.
		Transport:              kafkaauth.Transport(),
		Balancer:               &kafka.Hash{}, // key-based partitioning
		AllowAutoTopicCreation: false,
		RequiredAcks:           kafka.RequireAll,
		// BatchTimeout is how long the writer waits for a batch to fill before
		// flushing it anyway. It only ever cost us latency when drain produced
		// one message at a time and every message waited out the full window;
		// now that a drain hands over the whole batch at once, this is just the
		// tail latency on a partial final batch. 10ms keeps that small.
		BatchTimeout: 10 * time.Millisecond,
		// Let one drain flush in as few round trips as possible rather than
		// being split into the default 100-message batches.
		BatchSize: outboxBatchSize,
		// Stated, not inherited — see maxPublishBytes. The store checks the
		// same number before a row is ever offered, so the two cannot drift.
		BatchBytes: maxPublishBytes,
	}
	return newOutboxPoller(st, w, brokers, log, opts)
}

func newOutboxPoller(st *store.Store, w publisher, brokers []string, log *slog.Logger, opts OutboxOptions) *OutboxPoller {
	if opts.PollInterval <= 0 {
		opts.PollInterval = 500 * time.Millisecond
	}
	p := &OutboxPoller{store: st, writer: w, log: log, brokers: brokers, opts: opts}
	if wm, err := workermetrics.Install(prometheus.DefaultRegisterer, "messaging-svc"); err == nil {
		p.depth = workermetrics.NewPendingSampler(wm.Queue("outbox"), depthSampleInterval)
	} else {
		log.Warn("worker metrics not registered", "err", err)
	}
	return p
}

const (
	depthSampleInterval = 5 * time.Second
	depthSampleCap      = 10_000
)

// sampleDepth refreshes worker_queue_depth at most every depthSampleInterval.
// A failed count keeps the previous value; it never affects publishing.
func (p *OutboxPoller) sampleDepth(ctx context.Context) {
	if p.depth == nil {
		return
	}
	if err := p.depth.Maybe(func() (int64, error) { return p.store.OutboxPendingCount(ctx, depthSampleCap) }); err != nil {
		p.log.Debug("outbox depth sample failed", "err", err)
	}
}

// Run loops until ctx is cancelled, draining the outbox on every wake-up and tick.
func (p *OutboxPoller) Run(ctx context.Context) {
	ticker := time.NewTicker(p.opts.PollInterval)
	defer ticker.Stop()
	defer p.writer.Close()

	wake := make(chan struct{}, 1)
	if p.opts.Listen {
		go p.store.ListenOutbox(ctx, wake,
			func(up bool) {
				if up {
					metrics.OutboxListenerUp.Set(1)
				} else {
					metrics.OutboxListenerUp.Set(0)
				}
			},
			func(err error) {
				p.log.Warn("outbox LISTEN connection lost; publishing falls back to the poll interval until it is re-established",
					"poll_interval", p.opts.PollInterval, "err", err)
			})
	}

	for {
		select {
		case <-ctx.Done():
			return
		case <-wake:
			metrics.OutboxWakeupsTotal.WithLabelValues("notify").Inc()
		case <-ticker.C:
			metrics.OutboxWakeupsTotal.WithLabelValues("poll").Inc()
		}
		p.drainWhileFull(ctx)
		p.sampleDepth(ctx)
	}
}

// drainWhileFull drains once and keeps going while batches come back full, so a
// backlog clears at publish speed instead of one batch per timer tick.
func (p *OutboxPoller) drainWhileFull(ctx context.Context) {
	for i := 0; i < maxDrainsPerWake && ctx.Err() == nil; i++ {
		if got := p.drain(ctx); got < outboxBatchSize {
			return
		}
	}
}

// drain makes one claim-publish-mark pass and returns how many rows it published.
func (p *OutboxPoller) drain(ctx context.Context) int {
	tracer := otel.Tracer("kafka")
	// The store owns the transaction so the claim can hold its row locks across
	// the produce; this callback is "put the whole batch on the wire", in ONE
	// WriteMessages call. A per-row callback would mean a per-row write, and a
	// single-message write waits out BatchTimeout before it flushes — which is
	// what used to cap this poller at roughly one message per batch window.
	stats, err := p.store.Drain(ctx, outboxBatchSize, store.DrainOptions{
		MaxPayloadBytes: maxPublishBytes,
	}, func(rows []store.OutboxRow) store.PublishOutcome {
		msgs := buildMessages(ctx, tracer, rows)
		wctx, cancel := context.WithTimeout(ctx, publishTimeout)
		defer cancel()
		// Per-key ordering survives: the Hash balancer routes by key, and
		// kafka-go preserves order within a batch per partition.
		outcome := p.writeRows(wctx, rows, msgs)
		switch {
		case outcome.BatchErr != nil:
			metrics.OutboxPublishFailuresTotal.WithLabelValues("batch").Inc()
			p.log.Error("outbox publish failed", "count", len(msgs), "err", outcome.BatchErr)
		case len(outcome.Failed) > 0:
			metrics.OutboxPublishFailuresTotal.WithLabelValues("row").Add(float64(len(outcome.Failed)))
			p.log.Error("kafka rejected individual outbox rows; they are retried with backoff and the rest were published",
				"rejected", len(outcome.Failed), "batch", len(msgs))
		}
		return outcome
	})

	metrics.OutboxPublishedTotal.Add(float64(stats.Published))
	for _, d := range stats.PublishLatencies {
		metrics.OutboxPublishLatencySeconds.Observe(d.Seconds())
	}
	if stats.DeadLettered > 0 {
		metrics.OutboxDeadLetteredTotal.Add(float64(stats.DeadLettered))
		// ERROR, not warn. A quarantined row is an event a user's action
		// produced that no consumer will ever see — a message that will not be
		// delivered, a notification that will not fire. It is silent to the
		// user and invisible in the request logs, so this line and the metric
		// beside it are the only evidence it happened.
		p.log.Error("outbox rows dead-lettered; events accepted but never published",
			"count", stats.DeadLettered,
			"detail", "inspect: SELECT id, topic, publish_attempts, publish_error FROM outbox WHERE dead_lettered_at IS NOT NULL")
	}
	if err != nil {
		p.log.Error("outbox drain failed", "err", err)
	}
	return stats.Published
}

// writeRows puts the batch on the wire and reports the row-level outcome.
//
// The common case is one WriteMessages call. The exception is a topic-level
// rejection: kafka-go resolves every message's topic metadata BEFORE it sends
// anything (writer.go, WriteMessages → partitions) and returns a failure there —
// e.g. UnknownTopicOrPartition — as a plain error for the whole call, not as
// per-message WriteErrors. Taken as a whole-batch failure that rolls the batch
// back and re-claims the same rows in the same order on every wake, so one row
// for a missing topic starves every row behind it. Nothing was sent at that
// point, so the batch is retried here one topic at a time: the topic the broker
// rejects gets row-level (deferred) failures, every other topic publishes.
func (p *OutboxPoller) writeRows(ctx context.Context, rows []store.OutboxRow, msgs []kafka.Message) store.PublishOutcome {
	err := p.writer.WriteMessages(ctx, msgs...)
	outcome := outcomeOfWrite(rows, err)
	if outcome.BatchErr == nil || !isTopicRejection(err) {
		return outcome
	}

	var topics []string
	byTopic := map[string][]int{}
	for i, r := range rows {
		if _, seen := byTopic[r.Topic]; !seen {
			topics = append(topics, r.Topic)
		}
		byTopic[r.Topic] = append(byTopic[r.Topic], i)
	}

	failed := make(map[string]store.RowFailure)
	for _, topic := range topics {
		idx := byTopic[topic]
		terr := err // a single-topic batch was already tried exactly as it is
		if len(topics) > 1 {
			subRows := make([]store.OutboxRow, len(idx))
			subMsgs := make([]kafka.Message, len(idx))
			for j, i := range idx {
				subRows[j], subMsgs[j] = rows[i], msgs[i]
			}
			terr = p.writer.WriteMessages(ctx, subMsgs...)
			sub := outcomeOfWrite(subRows, terr)
			if sub.BatchErr == nil {
				for id, f := range sub.Failed { // per-message WriteErrors within this topic
					failed[id] = f
				}
				continue
			}
		}
		if !isTopicRejection(terr) {
			// Anything else (broker unreachable, deadline) is not about the rows:
			// keep the whole-batch semantics and let the batch backoff handle it.
			return store.PublishOutcome{BatchErr: terr}
		}
		for _, i := range idx {
			failed[rows[i].ID] = store.RowFailure{Err: terr, Defer: true}
		}
	}
	if len(failed) == 0 {
		return store.PublishOutcome{}
	}
	return store.PublishOutcome{Failed: failed}
}

// isTopicRejection reports whether err is the broker refusing a topic itself — it
// does not exist, the name is invalid, or this producer may not write to it. Those
// are properties of the rows bound for that topic, unlike a dial error or a
// deadline, which say nothing about any row.
func isTopicRejection(err error) bool {
	var ke kafka.Error
	if !errors.As(err, &ke) {
		return false
	}
	switch ke {
	case kafka.UnknownTopicOrPartition, kafka.InvalidTopic, kafka.TopicAuthorizationFailed:
		return true
	}
	return false
}

// outcomeOfWrite turns kafka-go's result into the store's row-level outcome.
//
// kafka-go reports a partial failure as WriteErrors, one entry per message in
// order, nil for each that was accepted. That distinction matters: treating it as
// a whole-batch failure re-claims the same rows, in the same order, on every tick,
// so one rejected row holds back everything claimed alongside it. Any other error
// (unreachable broker, deadline) says nothing about individual rows and stays a
// whole-batch failure.
func outcomeOfWrite(rows []store.OutboxRow, err error) store.PublishOutcome {
	if err == nil {
		return store.PublishOutcome{}
	}
	var we kafka.WriteErrors
	if !errors.As(err, &we) || len(we) != len(rows) {
		return store.PublishOutcome{BatchErr: err}
	}
	failed := make(map[string]store.RowFailure)
	for i, e := range we {
		if e != nil {
			failed[rows[i].ID] = store.RowFailure{Err: e, Defer: true}
		}
	}
	if len(failed) == 0 {
		return store.PublishOutcome{}
	}
	return store.PublishOutcome{Failed: failed}
}

// buildMessages turns claimed outbox rows into Kafka messages, one for one and
// in order, stamping each with a PRODUCER span's trace context.
//
// Split out from drain so it can be tested without a database or a broker. The
// bug it exists to catch is silent: injecting the trace headers into a loop
// COPY rather than into the slice element leaves the sent message with no
// headers at all, which loses the producer→consumer trace link and shows up
// only as gaps in a tracing UI nobody is looking at during a refactor.
func buildMessages(ctx context.Context, tracer trace.Tracer, rows []store.OutboxRow) []kafka.Message {
	msgs := make([]kafka.Message, len(rows))
	for i, r := range rows {
		msgs[i] = kafka.Message{
			Topic: r.Topic,
			Key:   []byte(r.Key),
			Value: r.Payload,
		}
		// Inject W3C trace context into the message headers so the consumer can
		// continue this trace. With tracing disabled the global tracer is a
		// no-op and the propagator injects nothing.
		spanCtx, span := tracer.Start(ctx, r.Topic+" send",
			trace.WithSpanKind(trace.SpanKindProducer),
			trace.WithAttributes(
				semconv.MessagingSystemKafka,
				semconv.MessagingDestinationName(r.Topic),
				semconv.MessagingOperationName("publish"),
			),
		)
		otel.GetTextMapPropagator().Inject(spanCtx, tracing.NewKafkaHeaderCarrier(&msgs[i].Headers))
		span.End()
	}
	return msgs
}

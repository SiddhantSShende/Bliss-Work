package fanout

import (
	"context"
	"encoding/json"
	"log/slog"
	"sync"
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
	"github.com/task-board/ws-gateway/internal/hub"
	"github.com/task-board/ws-gateway/internal/metrics"
	"github.com/task-board/ws-gateway/internal/safego"
	"github.com/task-board/ws-gateway/internal/tracing"
)

// outboxStore is the slice of *store.Store that fan-out needs, as an interface
// so the "withhold the commit on a durable outbox failure" path can be tested
// against a fake rather than a live Redis — the same reasoning
// internal/router.Store documents for the routed path.
type outboxStore interface {
	AppendOutboxMulti(ctx context.Context, userIDs []string, scoreMs int64, raw []byte) error
}

// messageReader is the slice of *kafka.Reader the consumer uses, so the commit
// behaviour can be driven in tests without a broker.
type messageReader interface {
	FetchMessage(ctx context.Context) (kafka.Message, error)
	CommitMessages(ctx context.Context, msgs ...kafka.Message) error
	Close() error
}

// Consumer subscribes to all fan-out topics, computes recipients, pushes to any
// locally-connected sockets, and persists each event to the per-user replay
// outbox.
//
// ── Live delivery does not wait for Redis ────────────────────────────────────
// An event is pushed to local sockets FIRST and written to the replay outbox
// second. The outbox write is what makes the event recoverable by a client that
// was offline, and the Kafka offset still does not move until it is durable —
// but a Redis outage or a slow Redis no longer holds every later event behind
// the one that cannot be written. See persist.go and deliverEvent.
type Consumer struct {
	reader messageReader
	store  outboxStore
	hub    *hub.Hub
	log    *slog.Logger

	// tracker holds the commit point back until every earlier record of a
	// partition is durable; queue holds the records whose write was deferred.
	tracker  *durable.Tracker
	queue    *durable.Retrier[*prepared]
	commitMu sync.Mutex // orders commits from Run and the persister
	// parker, when set, is where an owed write that can never succeed is made
	// durable instead (see WithParker).
	parker durable.Parker
	park   durable.ParkPolicy
	runCtx context.Context // set by Run before any goroutine starts
	// inline carries events to the bounded pool of writers (see persistWorkers).
	inline chan *inlineJob

	// storeDown is true from a failed outbox write until one succeeds. While it
	// is set, new events skip the inline attempt (which would only time out) and
	// go straight to the queue, so one probe at a time tests the dependency.
	lastOK    atomic.Int64 // unix nanos of the last successful outbox write
	storeDown atomic.Bool
	downSince atomic.Int64 // unix nanos of the first failure in this outage
}

// inlinePersistBudget bounds how long an event waits for its own outbox write
// before being deferred. Generous next to a healthy Redis (one pipelined round
// trip per chunk) and short enough that a slow one is handed to the persister
// before it can delay the next record.
var inlinePersistBudget = 2 * time.Second

// persistAttemptTimeout bounds one attempt by the background persister.
const persistAttemptTimeout = 5 * time.Second

// outboxChunkSize is how many recipients one pipelined outbox write covers. It
// keeps a single request to a bounded size for a very large audience while still
// costing one round trip per few hundred recipients rather than three per
// recipient.
const outboxChunkSize = 500

// persistWorkers is how many events may have their replay-outbox write in flight
// at once. The consume loop used to wait for each event's write before fetching
// the next, so Redis latency capped throughput (one round trip per event) and sat
// in front of every later event's live push. Writes are independent — each is an
// idempotent ZADD to per-user keys, ordered by occurredAt not by arrival — so they
// may overlap freely; only the COMMIT needs log order, and the watermark gives
// that. Bounded, so a slow Redis is met with back-pressure, not unbounded work.
var persistWorkers = 8

// persistQueueCap is how many events may wait for a free worker. Together with
// persistWorkers it bounds the payloads held for in-flight writes.
const persistQueueCap = 64

// healthyWindow is how recently a write must have succeeded for the store to
// count as taking writes when deciding whether to bisect a failing chunk.
var healthyWindow = 3 * time.Second

// chunkParallelism is how many chunks of one large audience are written at once.
const chunkParallelism = 4

// maxOutstandingRecords bounds how far consumption may run ahead of the commit
// point. When a dependency has been down long enough to fill it, fetching pauses
// (back-pressure) and the behaviour degrades to what it always was — nothing is
// dropped, and the records are still in Kafka, uncommitted — but only after this
// many events instead of immediately.
var maxOutstandingRecords = 5000

// inlinePersistAttempts is the number of quick tries an event gets inside
// inlinePersistBudget before being deferred.
const inlinePersistAttempts = 2

// outboxWriteRetryPolicy paces the quick inline retry. Short on purpose: this
// runs on the consumer goroutine, ahead of the next record. A var so tests can
// shrink it.
var outboxWriteRetryPolicy = backoff.Policy{Base: 20 * time.Millisecond, Max: 200 * time.Millisecond}

// fanoutRetryPolicy paces the persister's re-attempts of the event at the head
// of the queue. Capped so a sustained outage is probed periodically rather than
// hammered, jittered so every node does not retry in lockstep. A var so tests
// can shrink it.
var fanoutRetryPolicy = backoff.Policy{Base: 100 * time.Millisecond, Max: 5 * time.Second}

// New creates a Consumer.
//
// groupID must be unique per NODE (so this instance receives all partitions
// rather than sharing them with its peers) and STABLE across restarts of that
// node. Both halves matter and only the first used to hold: the id was
// "ws-gateway-"+nodeID with nodeID a UUID minted at process start, so every
// restart joined Kafka as a group that had never committed an offset and
// therefore began at StartOffset — the tip.
//
// In this mode the gateway is the only writer of the replay outbox, so events
// published while the pod was down were not just missed live, they were never
// written to anybody's catch-up buffer and no reconnect could recover them. A
// rolling deploy was a guaranteed silent hole in delivery. With a stable id the
// pod resumes from its committed offset and re-reads the gap.
//
// See config.BroadcastGroupID for how the identity is chosen and what it still
// cannot cover (a Deployment rollout mints new pod names).
func New(brokers []string, groupID string, st outboxStore, h *hub.Hub, log *slog.Logger) *Consumer {
	return newConsumer(kafka.NewReader(readerConfig(brokers, groupID)), st, h, log)
}

// readerConfig is the broadcast consumer's reader configuration, separate from
// New so a test can assert the tuning (notably MaxWait) without dialling a broker.
func readerConfig(brokers []string, groupID string) kafka.ReaderConfig {
	return kafka.ReaderConfig{
		Brokers:     brokers,
		GroupID:     groupID,
		GroupTopics: contract.FanoutTopics,
		MinBytes:    1,
		MaxBytes:    10e6,
		MaxWait:     kafkaauth.MaxWait(kafkaauth.DefaultMaxWait),
		// Applies ONLY to a group with no committed offset — i.e. the very first
		// start of a given group id. After that the committed offset takes over,
		// which is exactly what the stable id above makes reachable.
		StartOffset:    kafka.LastOffset,
		CommitInterval: time.Second,
		// nil unless KAFKA_SECURITY_PROTOCOL asks for TLS/SASL, which is
		// exactly what ReaderConfig wants for an unauthenticated broker.
		Dialer: kafkaauth.Dialer(),
	}
}

func newConsumer(r messageReader, st outboxStore, h *hub.Hub, log *slog.Logger) *Consumer {
	c := &Consumer{reader: r, store: st, hub: h, log: log, tracker: durable.NewTracker(),
		inline: make(chan *inlineJob, persistQueueCap), park: DefaultParkPolicy, runCtx: context.Background()}
	c.queue = &durable.Retrier[*prepared]{
		Attempt: c.attemptDeferred,
		Done:    func(j *durable.Job[*prepared]) { c.commit(c.runCtx, j.Entry) },
		Workers: retryWorkers, AttemptTimeout: persistAttemptTimeout,
	}
	return c
}

// Run consumes until ctx is cancelled.
//
// ── FetchMessage + CommitMessages, not ReadMessage ───────────────────────────
// kafka-go's ReadMessage is FetchMessage followed by CommitMessages, so the
// offset is queued for commit as part of the READ — before anything has been
// written to the replay outbox. With CommitInterval set, that commit can land
// while the event is still being processed, and a crash in that window skips it
// permanently: the outbox write never happened, and the offset says it did.
//
// Fetching and committing explicitly moves the commit after the work, which is
// the at-least-once posture this pipeline is designed around — every consumer
// dedupes on eventId and the outbox write is an idempotent ZADD, so a duplicate
// costs nothing and a gap costs a message.
//
// ── Ordering and durability ──────────────────────────────────────────────────
// Records are fetched and pushed live in log order on this goroutine, exactly as
// before. What is decoupled is the DURABLE write: a record whose outbox write
// cannot complete promptly is handed to the persister and the loop moves on.
// Its offset — and every later one in its partition — stays uncommitted until it
// is durable (commitTracker), so a crash re-reads from the oldest incomplete
// record and re-delivers, which clients dedupe. Nothing is committed that is not
// durable, and nothing is skipped.
func (c *Consumer) Run(ctx context.Context) {
	defer func() { _ = c.reader.Close() }()
	c.log.Info("kafka fan-out consumer started", "topics", contract.FanoutTopics)
	c.runCtx = ctx
	c.queue.Policy = fanoutRetryPolicy
	var paused atomic.Bool
	metrics.SetFanoutPersistProbe(c.queue.Stats)
	metrics.SetFanoutCommitProbe(func() (int, bool) { return c.tracker.Outstanding(), paused.Load() })

	persisterDone := make(chan struct{})
	safego.Go(c.log, "fanout.persister", func() {
		defer close(persisterDone)
		c.queue.Run(ctx)
	})
	defer func() { <-persisterDone }()

	var writers sync.WaitGroup
	for i := 0; i < persistWorkers; i++ {
		writers.Add(1)
		safego.Go(c.log, "fanout.writer", func() {
			defer writers.Done()
			c.runWriter(ctx)
		})
	}
	defer writers.Wait()

	for {
		if c.tracker.Outstanding() >= maxOutstandingRecords {
			paused.Store(true)
			c.log.Warn("fan-out consumption paused: too many records are uncommittable",
				"outstanding", c.tracker.Outstanding(), "limit", maxOutstandingRecords)
		}
		ok := c.tracker.WaitBelow(ctx, maxOutstandingRecords)
		paused.Store(false)
		if !ok {
			return
		}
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
		// CONSUMER span as a child of the producer's injected trace context. With
		// tracing disabled the extracted context is empty and the span is a no-op.
		hdrs := msg.Headers
		msgCtx := otel.GetTextMapPropagator().Extract(ctx, tracing.NewKafkaHeaderCarrier(&hdrs))
		msgCtx, span := otel.Tracer("kafka").Start(msgCtx, msg.Topic+" process",
			trace.WithSpanKind(trace.SpanKindConsumer),
			trace.WithAttributes(
				semconv.MessagingSystemKafka,
				semconv.MessagingDestinationName(msg.Topic),
				semconv.MessagingOperationName("process"),
			),
		)
		c.deliverEvent(ctx, msgCtx, msg)
		span.End()
	}
}

// commit releases a finished record's share of the commit point. A commit
// failure is logged and NOT retried here: the next successful commit carries
// this offset with it, and blocking the loop on it would stall live delivery for
// a bookkeeping error whose worst case is re-reading an event the clients
// already dedupe.
func (c *Consumer) commit(ctx context.Context, e *durable.Entry) {
	c.commitMu.Lock()
	defer c.commitMu.Unlock()
	m, ok := c.tracker.Finish(e)
	if !ok {
		return
	}
	if err := c.reader.CommitMessages(ctx, m); err != nil && ctx.Err() == nil {
		metrics.StageError(metrics.StageFanoutCommit, err)
		c.log.Warn("kafka commit failed; event will be re-read",
			"topic", m.Topic, "partition", m.Partition, "offset", m.Offset, "err", err)
	}
}

// prepared is an event ready to be pushed and persisted.
type prepared struct {
	typ        string
	eventID    string
	recipients []string
	score      int64
	occurredAt time.Time
	payload    []byte // what sockets receive
	outbox     []byte // what the replay outbox stores (possibly a compact reference)

	// hadSuccess records that the LATEST attempt landed at least one write, i.e. the
	// store was taking writes for this event just now. Deliberately not sticky: an
	// event whose first chunk landed before Redis went down is not evidence that it
	// is up.
	hadSuccess bool
	// pending are the recipient chunks whose outbox write is still owed. A chunk
	// leaves the list when its write succeeds, so a retry repeats only what failed.
	pending [][]string
	// refusals counts, per owed recipient, the consecutive attempts Redis refused
	// their write outright (see durable.Rejected); the parking policy treats them
	// differently from ones that merely failed to be served.
	refusals map[string]int
	offline  []string // recipients with no local socket when pushed live
}

// prepare decodes raw and computes its recipients. ok is false for an event that
// must simply be skipped — unparseable, or addressed to no one — so its offset
// is free to move.
func (c *Consumer) prepare(raw []byte) (p prepared, ok bool) {
	var ev contract.Event
	if err := json.Unmarshal(raw, &ev); err != nil {
		c.log.Warn("skip unparseable event", "err", err)
		metrics.FanoutEventsSkippedTotal.WithLabelValues(metrics.SkipUnparseable).Inc()
		return prepared{}, false
	}
	recipients := ev.RecipientsOf()
	if len(recipients) == 0 {
		// Internal-only or unknown event type — never pushed to a socket.
		c.log.Debug("fanout: no recipients", "type", ev.Type)
		return prepared{}, false
	}
	// Recipients are resolved; the routing metadata has done its job. Strip it
	// BEFORE the per-recipient work, because everything after happens once per
	// recipient and this is precisely the multiplication that made channel
	// fan-out quadratic in roster size. See contract.DeliveryPayload.
	payload := contract.DeliveryPayload(raw)
	// Zero when absent or malformed; the latency histogram then skips the event
	// rather than recording a made-up number.
	occurredAt, _ := time.Parse(time.RFC3339Nano, ev.OccurredAt)
	return prepared{
		pending:    chunk(recipients, outboxChunkSize),
		typ:        ev.Type,
		eventID:    ev.EventID,
		recipients: recipients,
		score:      contract.EpochMs(ev.OccurredAt),
		occurredAt: occurredAt,
		payload:    payload,
		// The outbox may store a smaller reference instead (message.created only —
		// see contract.TryCompact); LIVE delivery always uses the full `payload`,
		// never the outbox copy, since a socket has no reconstruction step.
		outbox: contract.TryCompact(&ev, payload),
	}, true
}

// deliverEvent handles one fetched record: push it live, make it durable, and
// commit — or defer the durable write and move on.
func (c *Consumer) deliverEvent(ctx, msgCtx context.Context, msg kafka.Message) {
	e := c.tracker.Begin(msg)
	// Counted once per event, not per retry, so retries do not inflate it.
	metrics.FanoutEventsConsumed.Inc()
	if !msg.Time.IsZero() {
		metrics.FanoutEventAgeSeconds.WithLabelValues(msg.Topic).Observe(time.Since(msg.Time).Seconds())
	}

	p, ok := c.prepare(msg.Value)
	if !ok {
		c.commit(ctx, e)
		return
	}
	metrics.FanoutRecipientsTotal.Add(float64(len(p.recipients)))
	c.pushLive(&p)

	job := &inlineJob{entry: e, ev: p, msgCtx: msgCtx}
	if !c.storeDown.Load() {
		// Hand the write to the writer pool and move straight on to the next
		// record: its live push no longer waits for this event's Redis round trip.
		// The send blocks only when persistQueueCap events are already waiting —
		// back-pressure from a saturated Redis, bounded in memory.
		select {
		case c.inline <- job:
			return
		case <-ctx.Done():
			return
		}
	}
	c.defer_(job)
}

// defer_ hands an event whose write could not be completed promptly to the
// ordered background persister, which retries it until it is durable.
func (c *Consumer) defer_(j *inlineJob) {
	metrics.FanoutPersistDeferredTotal.Inc()
	c.log.Debug("fanout: persistence deferred", "type", j.ev.typ, "topic", j.entry.Topic(),
		"partition", j.entry.Partition(), "offset", j.entry.Offset())
	c.queue.Add(&durable.Job[*prepared]{Entry: j.entry, Data: &j.ev})
}

// inlineJob is an event pushed live and waiting for its first write attempt.
type inlineJob struct {
	entry  *durable.Entry
	ev     prepared
	msgCtx context.Context
}

// runWriter is one of the pool's writers: a short, time-boxed attempt, then commit
// on success or hand-off to the persister on failure.
func (c *Consumer) runWriter(ctx context.Context) {
	for {
		select {
		case <-ctx.Done():
			return
		case j := <-c.inline:
			pctx, cancel := context.WithTimeout(j.msgCtx, inlinePersistBudget)
			err := c.persistQuickly(pctx, &j.ev)
			cancel()
			if err == nil {
				c.commit(ctx, j.entry)
				continue
			}
			c.markStoreDown(err, j.entry)
			c.defer_(j)
		}
	}
}

// pushLive hands the event to every recipient with a socket on this node, and
// notes the ones without.
//
// `live` records whether a socket for the recipient existed on this node at
// delivery time — the decisive signal when diagnosing "messages need a refresh"
// (live=false for an online user ⇒ socket churn, not a fan-out gap). It is also
// the amplification measurement: every pod computes every recipient of every
// event, so live=false is work done for a user this pod does not serve.
func (c *Consumer) pushLive(p *prepared) {
	for _, uid := range p.recipients {
		if c.hub.Fanout(uid, p.payload) {
			metrics.FanoutDeliveredTotal.Inc()
		} else {
			metrics.FanoutDiscardedTotal.Inc()
			p.offline = append(p.offline, uid)
		}
	}
	if !p.occurredAt.IsZero() {
		metrics.FanoutDeliveryLatencySeconds.Observe(time.Since(p.occurredAt).Seconds())
	}
}

// persistQuickly makes up to inlinePersistAttempts tries within ctx.
func (c *Consumer) persistQuickly(ctx context.Context, p *prepared) error {
	var err error
	for attempt := 1; attempt <= inlinePersistAttempts; attempt++ {
		if err = c.persist(ctx, p, false); err == nil {
			return nil
		}
		if attempt == inlinePersistAttempts || !outboxWriteRetryPolicy.Sleep(ctx.Done(), attempt) {
			break
		}
	}
	return err
}

// persist writes the event to the replay outbox of every recipient not yet
// durable, in pipelined chunks, up to chunkParallelism at a time. Chunks are
// independent (different users' keys), so one failing does not hold up the others:
// those that succeed are done for good, and a retry repeats only the rest. The
// write is an idempotent ZADD of the same member, so repeating any part of it — or
// the whole of it, after a crash — changes nothing.
//
// With isolate set, a failed chunk of several recipients is split in two before
// the next attempt. If the cause is one recipient whose key cannot be written, the
// good recipients become durable within a few attempts and only the bad one stays
// owed — rather than one bad key keeping a whole chunk of unrelated users out of
// the replay outbox for as long as it fails.
func (c *Consumer) persist(ctx context.Context, p *prepared, isolate bool) error {
	if len(p.pending) == 0 {
		return nil
	}
	type result struct {
		chunk []string
		err   error
	}
	results := make([]result, len(p.pending))
	sem := make(chan struct{}, chunkParallelism)
	var wg sync.WaitGroup
	for i, ch := range p.pending {
		wg.Add(1)
		sem <- struct{}{}
		go func() {
			defer wg.Done()
			defer func() { <-sem }()
			err := c.store.AppendOutboxMulti(ctx, ch, p.score, p.outbox)
			metrics.FanoutOutboxWritesTotal.WithLabelValues(metrics.Result(err)).Add(float64(len(ch)))
			if err != nil {
				metrics.StageError(metrics.StageFanoutPersist, err)
			}
			results[i] = result{ch, err}
		}()
	}
	wg.Wait()

	var firstErr error
	var failed [][]string // opaque failures: the whole chunk is owed
	var exact []string    // failures that name their users
	var rejected []string
	succeeded := false
	for _, r := range results {
		if r.err == nil {
			succeeded = true
			continue
		}
		if firstErr == nil {
			firstErr = r.err
		}
		if _, ok := durable.AsPartial(r.err); ok {
			users, rej := durable.Split(r.err, r.chunk)
			succeeded = succeeded || len(users) < len(r.chunk)
			exact = append(exact, users...)
			rejected = append(rejected, rej...)
			continue
		}
		failed = append(failed, r.chunk)
	}
	if len(exact) > 0 {
		failed = append(failed, chunk(exact, outboxChunkSize)...)
	}
	// Splitting only helps when the store is demonstrably taking writes — this
	// event has had a chunk land, or any write has landed lately; during an outage
	// it would just multiply failing requests.
	p.hadSuccess = succeeded
	p.refusals = durable.NextRefusals(p.refusals, rejected)
	if succeeded {
		c.lastOK.Store(time.Now().UnixNano())
	}
	healthy := p.hadSuccess || time.Since(time.Unix(0, c.lastOK.Load())) < healthyWindow
	if isolate && healthy {
		var split [][]string
		for _, ch := range failed {
			if len(ch) > 1 {
				mid := len(ch) / 2
				split = append(split, ch[:mid], ch[mid:])
			} else {
				split = append(split, ch)
			}
		}
		failed = split
	}
	p.pending = failed
	return firstErr
}

// chunk splits ids into groups of at most n, sharing the backing array.
func chunk(ids []string, n int) [][]string {
	var out [][]string
	for len(ids) > n {
		out = append(out, ids[:n:n])
		ids = ids[n:]
	}
	return append(out, ids)
}

// markStoreDown records the start of an outage once and logs it once, rather
// than per event.
func (c *Consumer) markStoreDown(err error, e *durable.Entry) {
	// One failed write is not an outage. If other writes have landed lately the
	// store is up and this event is the problem (a key Redis will not take), so
	// the flag stays clear and later events keep their direct path to the pool
	// instead of queuing behind it.
	if time.Since(time.Unix(0, c.lastOK.Load())) < healthyWindow {
		return
	}
	if c.storeDown.CompareAndSwap(false, true) {
		c.downSince.Store(time.Now().UnixNano())
		c.log.Warn("replay outbox unavailable: continuing live delivery, deferring durable writes; offsets stay uncommitted until they succeed",
			"topic", e.Topic(), "partition", e.Partition(), "offset", e.Offset(), "err", err)
	}
}

// recovered runs after a deferred write finally succeeds: clears the outage
// flag, and re-pushes to recipients who had no socket when the event was first
// pushed — one may have connected in the meantime, and its replay (if it
// already ran) predates this write. Clients dedupe on eventId, so a recipient
// that did already receive it is unaffected.
func (c *Consumer) recovered(p *prepared, attempts int, _ time.Time) {
	for _, uid := range p.offline {
		c.hub.Fanout(uid, p.payload)
	}
	if c.storeDown.CompareAndSwap(true, false) {
		since := time.Duration(time.Now().UnixNano() - c.downSince.Load())
		c.log.Info("replay outbox recovered", "outage", since.Round(time.Millisecond), "attempts", attempts)
	}
}

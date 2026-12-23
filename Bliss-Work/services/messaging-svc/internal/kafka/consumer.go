package kafka

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"strings"
	"time"

	"github.com/segmentio/kafka-go"
	"go.opentelemetry.io/otel"
	semconv "go.opentelemetry.io/otel/semconv/v1.26.0"
	"go.opentelemetry.io/otel/trace"

	"github.com/task-board/messaging-svc/internal/blob"
	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
	"github.com/task-board/messaging-svc/internal/tracing"
	"github.com/task-board/shared-kafkaauth"
)

// startConsumeSpan extracts W3C trace context from a Kafka message's headers and
// starts a CONSUMER-kind span "<topic> process" as a child of that context. With
// tracing disabled the extracted context is empty and the span is a no-op. The
// caller must End() the returned span (e.g. via defer).
func startConsumeSpan(ctx context.Context, m kafka.Message) (context.Context, trace.Span) {
	hdrs := m.Headers
	msgCtx := otel.GetTextMapPropagator().Extract(ctx, tracing.NewKafkaHeaderCarrier(&hdrs))
	return otel.Tracer("kafka").Start(msgCtx, m.Topic+" process",
		trace.WithSpanKind(trace.SpanKindConsumer),
		trace.WithAttributes(
			semconv.MessagingSystemKafka,
			semconv.MessagingDestinationName(m.Topic),
			semconv.MessagingOperationName("process"),
		),
	)
}

// A handler that reports failure is retried IN PLACE — the next message is not
// fetched until this one is done — because Kafka tracks one offset per
// partition: committing any LATER message moves the group past an earlier one
// that failed and was never retried, so "withhold the commit and let a restart
// redeliver it" only holds if nothing else commits first. Retrying in place is
// what makes it hold.
//
// The pause starts at handleRetryBackoff and doubles up to maxHandleBackoff and
// stays there, for as long as it takes. There is deliberately NO attempt limit:
// a handler reports false only for a failure a retry can cure (the database or
// the disk is unavailable, a conflict, a timeout), and committing past such an
// event would lose it silently — a user.created that never reaches
// user_projection, an org.deleted that never purges — the moment an outage
// outlasted whatever limit was chosen. A message that can NEVER succeed (bad
// JSON, a bad id, a constraint violation) is not retried at all: its handler
// reports true after logging and counting the skip (see skipMalformed /
// skipIfPermanent), so it cannot stall the partition either.
// Vars, not consts, only so a test need not wait.
var (
	handleRetryBackoff = time.Second
	maxHandleBackoff   = 30 * time.Second
)

// handleWithRetry runs handle until it reports the offset safe to commit,
// pausing between failures. It returns false ONLY when ctx ends first, and the
// message must then be left uncommitted so a restart redelivers it.
//
// It never gives up on its own: see the comment above on why unbounded retry,
// not a bounded one, is the only way to keep "never commit an unprocessed
// event" true across a long outage. Shutdown stays responsive because both the
// handler's context and the pause between attempts end with ctx.
func handleWithRetry(ctx context.Context, log *slog.Logger, what string, m kafka.Message, handle func(context.Context) bool) bool {
	// "task projector" -> "task_projector": the metric label is the consumer's
	// name, a handful of fixed values chosen in code.
	consumer := strings.ReplaceAll(what, " ", "_")
	head := metrics.ConsumerHeadEventAgeSeconds.WithLabelValues(consumer)
	defer head.Set(0)
	started := time.Now()
	backoff := handleRetryBackoff
	for attempt := 1; ; attempt++ {
		if !m.Time.IsZero() {
			head.Set(time.Since(m.Time).Seconds())
		}
		msgCtx, span := startConsumeSpan(ctx, m)
		ok := handle(msgCtx)
		span.End()
		if ok {
			metrics.ConsumerProcessSeconds.WithLabelValues(consumer).Observe(time.Since(started).Seconds())
			if !m.Time.IsZero() {
				metrics.ConsumerEventAgeSeconds.WithLabelValues(consumer).Observe(time.Since(m.Time).Seconds())
			}
			return true
		}
		log.Warn(what+" handler failed, retrying",
			"topic", m.Topic, "partition", m.Partition, "offset", m.Offset,
			"attempt", attempt, "retry_in", backoff)
		select {
		case <-ctx.Done():
			return false
		case <-time.After(backoff):
		}
		backoff = min(backoff*2, maxHandleBackoff)
	}
}

// AuthConsumer consumes auth.events, maintains the user_projection, and erases
// an organization's data when it is deleted.
type AuthConsumer struct {
	store *store.Store
	// blobs is needed for org deletion and nothing else. Attachment BYTES live
	// on disk rather than in Postgres and are not application-encrypted, so
	// neither the database purge nor the crypto-shred reaches them.
	blobs blob.Store
	log   *slog.Logger
	r     *kafka.Reader
}

// NewAuthConsumer builds a reader bound to the "messaging-svc" consumer group.
func NewAuthConsumer(st *store.Store, blobs blob.Store, brokers []string, log *slog.Logger) *AuthConsumer {
	r := kafka.NewReader(kafka.ReaderConfig{
		Brokers:        brokers,
		GroupID:        "messaging-svc",
		Topic:          events.TopicAuth,
		MinBytes:       1,
		MaxBytes:       10e6,
		CommitInterval: time.Second,
		// nil unless KAFKA_SECURITY_PROTOCOL asks for TLS/SASL, which is
		// exactly what ReaderConfig wants for an unauthenticated broker.
		Dialer: kafkaauth.Dialer(),
	})
	return &AuthConsumer{store: st, blobs: blobs, log: log, r: r}
}

// Run consumes until ctx is cancelled.
//
// FetchMessage + an explicit CommitMessages after a SUCCESSFUL handle, not
// ReadMessage: ReadMessage commits the offset itself before returning
// whenever the reader belongs to a consumer group (see kafka-go's own doc
// comment on it), which means a transient Postgres error or a panic partway
// through handling one message would already have advanced past it — the
// event is gone, with no error and no way to ever retry it. Withholding the
// commit on failure means a restart redelivers this message instead.
//
// A failed message is retried in place (handleWithRetry) rather than skipped,
// so a later message's commit cannot carry the offset past it. handle()'s
// dedup insert is what makes redelivering an already-applied message safe.
func (c *AuthConsumer) Run(ctx context.Context) {
	defer c.r.Close()
	for {
		m, err := c.r.FetchMessage(ctx)
		if err != nil {
			if errors.Is(err, context.Canceled) {
				return
			}
			c.log.Error("auth consumer read failed", "err", err)
			// Same 1s backoff every other consumer in this codebase uses on a
			// FetchMessage error (see ws-gateway/internal/fanout/fanout.go's
			// Consumer.Run) — without it, a Kafka outage turns this into a
			// tight busy-loop that also floods the logs for its duration.
			select {
			case <-ctx.Done():
				return
			case <-time.After(time.Second):
			}
			continue
		}
		if !handleWithRetry(ctx, c.log, "auth consumer", m, func(msgCtx context.Context) bool {
			ok := c.handleSafely(msgCtx, m.Value)
			if !ok {
				// This consumer retries every failure indefinitely and does not
				// classify them, unlike the task projector which counts its own.
				metrics.ConsumerRetriesTotal.WithLabelValues("auth_consumer", "unclassified").Inc()
			}
			return ok
		}) {
			return // shutting down mid-retry: left uncommitted, so a restart redelivers it
		}
		if err := c.r.CommitMessages(ctx, m); err != nil {
			c.log.Error("auth consumer commit failed", "err", err)
		}
	}
}

// handleSafely recovers a panic in handle so one malformed or unexpected
// message cannot crash the whole consumer process — a crash-loop would also
// redeliver every OTHER partition's in-flight, not-yet-committed message on
// restart, a much bigger blast radius than logging this one and moving on.
// Reports false (do not commit) on a recovered panic, same as any other
// transient failure.
func (c *AuthConsumer) handleSafely(ctx context.Context, value []byte) (ok bool) {
	defer func() {
		if r := recover(); r != nil {
			c.log.Error("auth consumer handler panicked", "panic", r)
			ok = false
		}
	}()
	return c.handle(ctx, value)
}

// handle processes one message and reports whether its offset is safe to
// commit: true for a genuine success OR a message this consumer deliberately
// skips (malformed payload, an event type it does not handle — retrying
// either would never produce a different outcome); false only for a real
// failure, so Run leaves the offset uncommitted and a restart retries it.
func (c *AuthConsumer) handle(ctx context.Context, value []byte) bool {
	var head struct {
		Type    string `json:"type"`
		EventID string `json:"eventId"`
	}
	if err := json.Unmarshal(value, &head); err != nil {
		return skipMalformed(c.log, "auth", "auth consumer bad json", "err", err)
	}
	// Org deletion is handled before the dedup claim below, deliberately: the
	// purge empties consumed_events for this org, so a claim would delete
	// itself and a redelivery would look new. PurgeOrg is idempotent instead,
	// which is the property that actually matters.
	if head.Type == events.TypeOrgDeleted {
		return c.purgeOrg(ctx, value)
	}

	switch head.Type {
	case events.TypeUserCreated, events.TypeUserDeactivated,
		events.TypeUserReactivated, events.TypeUserRemoved, events.TypeUserAnonymised:
	default:
		return true
	}

	// Cheap pre-check, not a claim: skip straight past an already-applied
	// redelivery without redoing its write. The actual claim happens only
	// after that write succeeds, below — claiming here instead would make a
	// genuine write failure indistinguishable from success the moment this
	// event is redelivered, since the check would then report "already done"
	// and skip the retry this fix exists to enable.
	done, err := c.store.IsConsumed(ctx, head.EventID)
	if err != nil {
		return skipIfPermanent(c.log, "auth", "dedup check failed", err, "eventId", head.EventID)
	}
	if done {
		return true
	}

	if head.Type == events.TypeUserAnonymised {
		// Account deletion. Unlike removal, the name is NOT kept: the projection is overwritten with the
		// tombstone and the stored email address is erased (messages stay, attributed to "Deleted user").
		var evt events.UserAnonymised
		if err := json.Unmarshal(value, &evt); err != nil {
			return skipMalformed(c.log, "auth", "auth consumer decode user.anonymised", "err", err)
		}
		if evt.UserID == "" || evt.OrgID == "" {
			return skipMalformed(c.log, "auth", "auth consumer user.anonymised without userId/orgId")
		}
		if err := c.store.AnonymiseUser(ctx, evt.UserID, evt.OrgID, evt.Username, evt.DisplayName); err != nil {
			return skipIfPermanent(c.log, "auth", "user_projection anonymise failed", err, "userId", evt.UserID, "eventId", head.EventID)
		}
		if _, err := c.store.MarkConsumed(ctx, head.EventID); err != nil {
			return skipIfPermanent(c.log, "auth", "dedup insert failed", err, "eventId", head.EventID)
		}
		c.log.Info("user_projection anonymised", "userId", evt.UserID)
		return true
	}

	if head.Type != events.TypeUserCreated {
		// Membership lifecycle. The row stays — a departed member's name still
		// has to render on everything they left behind — only `active` moves.
		var evt events.MembershipChanged
		if err := json.Unmarshal(value, &evt); err != nil {
			return skipMalformed(c.log, "auth", "auth consumer decode membership change", "type", head.Type, "err", err)
		}
		active := head.Type == events.TypeUserReactivated
		if err := c.store.SetUserActive(ctx, evt.UserID, active); err != nil {
			return skipIfPermanent(c.log, "auth", "user_projection set active failed", err, "userId", evt.UserID, "eventId", head.EventID)
		}
		if _, err := c.store.MarkConsumed(ctx, head.EventID); err != nil {
			return skipIfPermanent(c.log, "auth", "dedup insert failed", err, "eventId", head.EventID)
		}
		c.log.Info("user_projection membership changed", "userId", evt.UserID, "active", active)
		return true
	}

	var evt events.UserCreated
	if err := json.Unmarshal(value, &evt); err != nil {
		return skipMalformed(c.log, "auth", "auth consumer decode user.created", "err", err)
	}
	if err := c.store.UpsertUser(ctx, evt.UserID, evt.OrgID, evt.Username, evt.DisplayName, evt.Email); err != nil {
		return skipIfPermanent(c.log, "auth", "upsert user_projection failed", err, "userId", evt.UserID, "eventId", head.EventID)
	}
	if _, err := c.store.MarkConsumed(ctx, head.EventID); err != nil {
		return skipIfPermanent(c.log, "auth", "dedup insert failed", err, "eventId", head.EventID)
	}
	c.log.Info("user_projection upserted", "userId", evt.UserID, "username", evt.Username)
	return true
}

// purgeOrg erases one organization: its rows, then its attachment bytes.
//
// Rows first. If the process dies between the two the blobs are orphaned but
// unreachable — no row references them and the crypto-shred already made every
// encrypted column unreadable — and the next redelivery finishes the job. The
// other order would leave rows pointing at files that are already gone, which
// renders as broken attachments rather than as an absent workspace.
//
// PurgeOrg's row deletes and RemoveOrg's blob sweep are both safe to repeat —
// deleting or unlinking something already gone is a no-op — so returning
// false on either failure and letting Run withhold the commit is what
// actually makes "the next redelivery finishes the job" true, rather than
// aspirational: before FetchMessage/CommitMessages replaced the old
// auto-committing ReadMessage, the offset was already gone by the time this
// function even started.
func (c *AuthConsumer) purgeOrg(ctx context.Context, value []byte) bool {
	var evt struct {
		OrgID string `json:"orgId"`
	}
	if err := json.Unmarshal(value, &evt); err != nil || evt.OrgID == "" {
		return skipMalformed(c.log, "auth", "auth consumer decode org.deleted", "err", err)
	}

	deleted, err := c.store.PurgeOrg(ctx, evt.OrgID)
	if err != nil {
		return skipIfPermanent(c.log, "auth", "org purge failed", err, "orgId", evt.OrgID)
	}
	// org_keys rows are gone now (committed, above) — drop this process's
	// cached plaintext DEKs for the org too, or they stay decryptable from
	// memory for up to DEKCacheTTLSecond despite the crypto-shred.
	c.store.PurgeOrgDEKs(evt.OrgID)
	if n, err := c.store.PurgeOrgCache(ctx, evt.OrgID); err != nil {
		// TTL-bound (minutes) and unreadable by now: log, never fail or retry the purge over a cache.
		c.log.Warn("org cache purge failed", "orgId", evt.OrgID, "removed", n, "err", err)
	}
	if err := c.blobs.RemoveOrg(evt.OrgID); err != nil {
		if errors.Is(err, blob.ErrBadKey) {
			// Not a UUID: no retry can make it one.
			return skipMalformed(c.log, "auth", "org blob purge refused a malformed orgId", "orgId", evt.OrgID, "err", err)
		}
		c.log.Error("org blob purge failed", "orgId", evt.OrgID, "err", err)
		return false
	}
	c.log.Warn("org purged", "orgId", evt.OrgID, "rows", deleted)
	return true
}

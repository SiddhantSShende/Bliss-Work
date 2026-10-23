package kafka

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"time"

	"github.com/segmentio/kafka-go"

	"github.com/task-board/messaging-svc/internal/events"
	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
	"github.com/task-board/shared-kafkaauth"
)

// task event type discriminants (mirrors packages/shared/src/types/events.ts).
const (
	typeTaskAssigned     = "task.assigned"
	typeTaskWithdrawn    = "task.withdrawn"
	typeTaskAcknowledged = "task.acknowledged"
	typeTaskCompleted    = "task.completed"
	typeTaskIgnored      = "task.ignored"
	typeTaskLeft         = "task.left"
	// task-svc's deadline sweeper: the deadline passed before the assignment was
	// completed. Shown on the inbox row as a MISSED badge.
	typeTaskMissed = "task.missed"
	// Internal-only (see packages/shared/src/types/events.ts's TaskDeleted):
	// an admin hard-deleted the task via task-svc's internal by-title endpoint.
	typeTaskDeleted = "task.deleted"
)

// TaskProjectionConsumer eagerly projects task.events.v1 into the messagingdb
// `inbox_items` table so the unified /inbox endpoint is a single keyset-paginated
// query against ONE table — no cross-service join at request time.
//
// Group: messaging-svc-inbox-tasks (separate from the existing AuthConsumer
// group so partition assignment + offset commit are independent).
//
// Dedup: dedicated consumed_events_inbox_tasks table — must NOT share with the
// existing per-event_id consumed_events used by AuthConsumer.
type TaskProjectionConsumer struct {
	store *store.Store
	log   *slog.Logger
	r     *kafka.Reader
}

// NewTaskProjectionConsumer builds the reader. brokers, log unchanged.
func NewTaskProjectionConsumer(st *store.Store, brokers []string, log *slog.Logger) *TaskProjectionConsumer {
	r := kafka.NewReader(kafka.ReaderConfig{
		Brokers:        brokers,
		GroupID:        "messaging-svc-inbox-tasks",
		Topic:          events.TopicTask,
		MinBytes:       1,
		MaxBytes:       10e6,
		CommitInterval: time.Second,
		// nil unless KAFKA_SECURITY_PROTOCOL asks for TLS/SASL, which is
		// exactly what ReaderConfig wants for an unauthenticated broker.
		Dialer: kafkaauth.Dialer(),
	})
	return &TaskProjectionConsumer{store: st, log: log, r: r}
}

// Run consumes until ctx is cancelled.
//
// FetchMessage + an explicit CommitMessages after the event has been APPLIED or
// durably PARKED (process) — see consumer.go's Run for why: ReadMessage commits
// before returning whenever the reader belongs to a consumer group, which could
// commit an offset before the message behind it was ever actually applied.
func (c *TaskProjectionConsumer) Run(ctx context.Context) {
	defer c.r.Close()
	for {
		m, err := c.r.FetchMessage(ctx)
		if err != nil {
			if errors.Is(err, context.Canceled) {
				return
			}
			c.log.Error("task projector read failed", "err", err)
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
		if !c.process(ctx, m) {
			return // shutting down mid-retry: left uncommitted, so a restart redelivers it
		}
		if err := c.r.CommitMessages(ctx, m); err != nil {
			c.log.Error("task projector commit failed", "err", err)
		}
	}
}

// Lag is the reader's current offset lag, for the scrape-time gauge in
// cmd/server. (kafka-go resets only its counters on Stats(); Lag is a gauge.)
func (c *TaskProjectionConsumer) Lag() int64 { return c.r.Stats().Lag }

// taskProjectorMaxAttempts is how many times an event that fails for a reason
// about the EVENT (not an outage) is attempted before it is parked. With the
// 1 s → 30 s backoff of handleWithRetry that is about a minute and a half —
// comfortably longer than the race it is meant to ride out (an assignee whose
// user.created projection is still arriving), and far shorter than the 21+ hours
// one such event once held a partition. A var only so a test need not wait.
var taskProjectorMaxAttempts = 8

const taskProjectorName = "task_projector"

// process applies one message and reports whether its offset is now safe to
// commit; false only when ctx ended first (leave it uncommitted for a restart).
//
// The commit rule is the one the whole codebase keeps: an event is committed
// past only when it has been applied, or when it has been durably recorded in
// consumer_dead_letters. Nothing is dropped, and a poison event cannot hold a
// partition for longer than the bounded retry below:
//
//   - applied                       → commit.
//   - can never succeed (malformed,
//     permanent data error)         → park, then commit.
//   - infrastructure trouble        → retry for as long as it lasts; the event is
//     fine and parking it needs the same database.
//   - anything else that keeps
//     failing                       → retry taskProjectorMaxAttempts times, then
//     park and commit.
//
// A parked event is NOT marked consumed, so re-driving it later (see
// cmd/redrive-dead-letters) runs the full handler again.
func (c *TaskProjectionConsumer) process(ctx context.Context, m kafka.Message) bool {
	// attempts is every try, for the parked record; eventFailures counts only the
	// failures that are about the event. An outage's retries must not use up the
	// allowance: after a long database outage the first event-class failure would
	// otherwise already be "attempt 500" and park the event with no retries at all.
	var attempts, eventFailures int
	var firstFailed time.Time

	return handleWithRetry(ctx, c.log, "task projector", m, func(msgCtx context.Context) bool {
		attempts++
		res := c.applySafely(msgCtx, m.Value)
		if res.done && res.skipped == "" {
			return true
		}
		if firstFailed.IsZero() {
			firstFailed = time.Now().UTC()
		}
		if res.skipped != "" {
			return c.park(msgCtx, m, res, res.skipped, attempts, firstFailed)
		}
		class := "event"
		if isInfrastructureError(res.err) {
			class = "infrastructure"
		}
		metrics.ConsumerRetriesTotal.WithLabelValues(taskProjectorName, class).Inc()
		if class == "infrastructure" {
			return false
		}
		eventFailures++
		if eventFailures < taskProjectorMaxAttempts {
			return false
		}
		return c.park(msgCtx, m, res, "retries_exhausted", attempts, firstFailed)
	})
}

// park durably records an event that is about to be committed past without being
// applied. Reports true (commit) only if the record was written; if it was not,
// the event stays uncommitted and is retried, loudly, rather than lost.
func (c *TaskProjectionConsumer) park(
	ctx context.Context, m kafka.Message, res projectResult, reason string, attempts int, first time.Time,
) bool {
	errText := ""
	if res.err != nil {
		errText = res.err.Error()
	}
	err := c.store.QuarantineConsumerEvent(ctx, store.DeadLetter{
		Consumer: taskProjectorName, Topic: m.Topic, Partition: m.Partition, Offset: m.Offset,
		OrgID: res.evt.OrgID, EventID: res.evt.EventID, EventType: res.evt.Type,
		Reason: reason, Err: errText, Attempts: attempts, Payload: m.Value, FirstFailedAt: first,
	})
	if err != nil {
		c.log.Error("task projector could not park an unapplied event; will retry rather than lose it",
			"topic", m.Topic, "partition", m.Partition, "offset", m.Offset, "reason", reason, "err", err)
		metrics.ConsumerRetriesTotal.WithLabelValues(taskProjectorName, "infrastructure").Inc()
		return false
	}
	metrics.ConsumerQuarantinedTotal.WithLabelValues(taskProjectorName, reason).Inc()
	// No payload, no task text: coordinates, ids and the reason only.
	c.log.Error("task projector parked an event it could not apply; offset will be committed",
		"topic", m.Topic, "partition", m.Partition, "offset", m.Offset,
		"eventId", res.evt.EventID, "type", res.evt.Type, "taskId", res.evt.TaskID,
		"reason", reason, "attempts", attempts, "err", errText)
	return true
}

// projectResult is the full outcome of applying one event.
type projectResult struct {
	// done: the offset is safe to commit (applied, ignored, or — with skipped set —
	// unappliable and awaiting parking by process).
	done bool
	// err is why the event was not applied (a retry, or the reason it was skipped).
	err error
	// skipped is "malformed" or "permanent_db" when the event can never be applied.
	skipped string
	// evt is the decoded envelope when it could be decoded, for the parked record.
	evt taskEvent
}

// Reapply runs the projection for one stored payload without the retry/commit
// machinery — the entry point for cmd/redrive-dead-letters. Every write the
// projector makes is an idempotent upsert, so re-driving an event that was
// partly applied (the inbox row, before the mail record failed) is safe.
func (c *TaskProjectionConsumer) Reapply(ctx context.Context, payload []byte) error {
	res := c.applySafely(ctx, payload)
	switch {
	case res.done && res.skipped == "":
		return nil
	case res.err != nil:
		return res.err
	default:
		return errors.New("event cannot be applied")
	}
}

// NewTaskProjectionRedriver builds a consumer that has no Kafka reader, only the
// handler, for cmd/redrive-dead-letters.
func NewTaskProjectionRedriver(st *store.Store, log *slog.Logger) *TaskProjectionConsumer {
	return &TaskProjectionConsumer{store: st, log: log}
}

// handleSafely recovers a panic in handle — see consumer.go's handleSafely
// for why a crash-loop is worse than logging and moving on to the next
// message. Reports false (do not commit) on a recovered panic.
func (c *TaskProjectionConsumer) handleSafely(ctx context.Context, value []byte) bool {
	return c.applySafely(ctx, value).done
}

// applySafely is apply with a recovered panic reported as a failure to retry.
func (c *TaskProjectionConsumer) applySafely(ctx context.Context, value []byte) (res projectResult) {
	defer func() {
		if r := recover(); r != nil {
			c.log.Error("task projector handler panicked", "panic", r)
			res = projectResult{done: false, err: fmt.Errorf("handler panicked: %v", r)}
		}
	}()
	return c.apply(ctx, value)
}

// taskEvent is the union envelope we partially decode for routing. Only the
// fields actually needed by the projector are extracted; everything else stays
// in the raw payload (forward-compatibility).
type taskEvent struct {
	Type           string `json:"type"`
	EventID        string `json:"eventId"`
	OrgID          string `json:"orgId"`
	OccurredAt     string `json:"occurredAt"`
	TaskID         string `json:"taskId"`
	AssigneeID     string `json:"assigneeId"`
	SenderID       string `json:"senderId"`
	StatusVersion  int64  `json:"statusVersion"`
	SenderUsername string `json:"senderUsername"`
	Title          string `json:"title"`
	Description    string `json:"description"`
	ChannelName    string `json:"channelName"`
}

// handle processes one message and reports whether its offset is safe to
// commit — see consumer.go's handle for the true/false contract.
func (c *TaskProjectionConsumer) handle(ctx context.Context, value []byte) bool {
	return c.apply(ctx, value).done
}

// apply is handle with the reason attached. See projectResult.
func (c *TaskProjectionConsumer) apply(ctx context.Context, value []byte) projectResult {
	var evt taskEvent
	if err := json.Unmarshal(value, &evt); err != nil {
		skipMalformed(c.log, "task_projector", "task projector bad json", "err", err)
		return projectResult{done: true, skipped: "malformed", err: err}
	}
	// fail reports a store error: a permanent one is skipped (and parked by
	// process), anything else is a retry carrying its cause.
	fail := func(msg string, err error, args ...any) projectResult {
		if ok, retryErr := skipIfPermanentErr(c.log, "task_projector", msg, err, args...); ok {
			return projectResult{done: true, skipped: "permanent_db", err: err, evt: evt}
		} else {
			return projectResult{err: retryErr, evt: evt}
		}
	}
	switch evt.Type {
	case typeTaskAssigned, typeTaskWithdrawn, typeTaskAcknowledged, typeTaskCompleted, typeTaskIgnored, typeTaskLeft, typeTaskMissed, typeTaskDeleted:
		// supported
	default:
		return projectResult{done: true, evt: evt}
	}

	// Cheap pre-check, not a claim — see consumer.go's IsConsumed call for
	// why: claiming here instead of after a successful write would make a
	// genuine write failure indistinguishable from success on redelivery.
	done, err := c.store.IsConsumedInboxTasks(ctx, evt.EventID)
	if err != nil {
		return fail("task projector dedup check failed", err, "eventId", evt.EventID)
	}
	if done {
		return projectResult{done: true, evt: evt}
	}

	occurred, err := time.Parse(time.RFC3339Nano, evt.OccurredAt)
	if err != nil {
		// Fall back to now — clock-skewed events should still project, but
		// the monotonic guard in upsert means we never rewind.
		occurred = time.Now().UTC()
	}

	var werr error
	switch evt.Type {
	case typeTaskAssigned:
		werr = c.store.InsertTaskInboxItem(
			ctx, evt.OrgID, evt.AssigneeID, evt.TaskID, evt.SenderID,
			evt.Title, evt.Description, occurred,
		)
		if werr == nil {
			// A durable Mail-history record of the assignment, independent of
			// whether email-worker's offline-gated SMTP relay ever fires for
			// it — see DeliverTaskAssignmentMail's own doc comment.
			werr = c.store.DeliverTaskAssignmentMail(ctx, store.TaskAssignmentMailInput{
				OrgID: evt.OrgID, EventID: evt.EventID, AssigneeID: evt.AssigneeID,
				SenderID: evt.SenderID, SenderUsername: evt.SenderUsername,
				Title: evt.Title, Description: evt.Description, ChannelName: evt.ChannelName,
				OccurredAt: occurred,
			})
		}
	case typeTaskWithdrawn:
		werr = c.store.DeleteTaskInboxItem(ctx, evt.AssigneeID, evt.TaskID, occurred)
	case typeTaskAcknowledged:
		werr = c.updateBadge(ctx, evt, occurred, "ACKNOWLEDGED")
	case typeTaskCompleted:
		werr = c.updateBadge(ctx, evt, occurred, "COMPLETED")
	case typeTaskLeft:
		werr = c.updateBadge(ctx, evt, occurred, "LEFT")
	case typeTaskMissed:
		werr = c.updateBadge(ctx, evt, occurred, "MISSED")
	case typeTaskIgnored:
		werr = c.store.HideTaskInboxItem(ctx, evt.AssigneeID, evt.TaskID, occurred)
	case typeTaskDeleted:
		werr = c.store.DeleteTaskInboxItem(ctx, evt.AssigneeID, evt.TaskID, occurred)
	}
	if werr != nil {
		return fail("task projector write failed", werr,
			"eventId", evt.EventID, "taskId", evt.TaskID, "type", evt.Type)
	}

	// Dedup AFTER the write, not before (separate table from AuthConsumer):
	// every write above is already an idempotent upsert, so a redelivery
	// replaying it is harmless — but marking consumed before a write that then
	// fails would make that failure permanent, since the redelivery this fix
	// exists to enable would just see the event already claimed and skip it.
	if _, err := c.store.MarkConsumedInboxTasks(ctx, evt.EventID); err != nil {
		return fail("task projector dedup failed", err, "eventId", evt.EventID)
	}
	return projectResult{done: true, evt: evt}
}

func (c *TaskProjectionConsumer) updateBadge(ctx context.Context, evt taskEvent, occurred time.Time, badge string) error {
	return c.store.UpdateTaskStatusBadge(ctx, evt.AssigneeID, evt.TaskID, badge, occurred)
}

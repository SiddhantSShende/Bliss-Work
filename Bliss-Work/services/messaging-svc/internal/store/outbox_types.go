package store

import "time"

// ── Outbox poller support ─────────────────────────────────────────────────────

// OutboxRow is one unpublished event.
type OutboxRow struct {
	ID      string
	Topic   string
	Key     string
	Payload []byte
}

// RowFailure is why ONE row of a batch was not accepted by the broker, when the
// broker said so row by row (kafka-go's WriteErrors) rather than failing the whole
// call.
type RowFailure struct {
	Err error
	// Defer marks a rejection the broker reported for this row specifically, as
	// opposed to a whole-call failure. A row that keeps being rejected is retried
	// with exponential backoff instead of on every tick, so it cannot occupy the
	// claim window ahead of healthy rows. The first two rejections are retried at
	// the normal pace, which covers a leader election; backoff starts at the third.
	// Either way the row is retried forever and never quarantined here.
	Defer bool
}

// PublishOutcome is what a publish callback reports for one batch.
type PublishOutcome struct {
	// BatchErr means the call failed as a whole (broker unreachable, timeout) and
	// nothing can be said about individual rows: none are marked, all are retried.
	BatchErr error
	// Failed holds the rows the broker rejected individually, keyed by row id. Every
	// other row of the batch was accepted and is marked published.
	Failed map[string]RowFailure
}

// DrainOptions bounds what the poller will keep trying.
//
// Both fields exist because a publish failure has two completely different
// causes and the old code treated them as one. A broker blip is transient and
// retrying is exactly right; a row the broker will never accept is permanent
// and retrying it forever stops the queue behind it. Without a way to tell them
// apart, the correct handling of the first became an outage from the second.
type DrainOptions struct {
	// MaxPayloadBytes quarantines a row BEFORE it is ever offered to the
	// producer. Deterministic and cheap: an oversized row is knowable from its
	// length, so there is no reason to learn it from N failed round trips —
	// and no reason to let it take the rest of its batch down with it, since
	// the producer rejects the whole WriteMessages call, not the one message.
	//
	// Zero disables the check.
	MaxPayloadBytes int

	// MaxAttempts quarantines a row after this many failed drains. This is the
	// backstop for permanent failures that are NOT about size — a topic that
	// does not exist, a payload the broker rejects for another reason — where
	// the only evidence is that it keeps failing.
	//
	// Zero disables the counter, restoring retry-forever.
	MaxAttempts int
}

// DrainStats reports what one drain did. Returned rather than logged in here so
// the caller owns the metrics namespace.
type DrainStats struct {
	Published    int
	DeadLettered int
	// Failed counts rows the broker rejected individually; Deferred is the subset
	// put on backoff.
	Failed   int
	Deferred int
	// PublishLatencies is created_at → published_at for each row published, on the
	// database clock, for the latency histogram.
	PublishLatencies []time.Duration
}

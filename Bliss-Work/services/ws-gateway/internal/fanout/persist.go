package fanout

import (
	"context"
	"time"

	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/metrics"
)

// The commit watermark (durable.Tracker) and the retry scheduler
// (durable.Retrier) are shared with the routed consumer and live in
// internal/durable. What is specific to broadcast delivery is here: what an
// event still owes (prepared.pending), how a failed attempt is retried, and when
// the remainder is parked.

// Tuning for the retry scheduler and the parker. Vars so tests can shrink them.
var (
	// retryWorkers is how many deferred events are re-attempted at once. A handful:
	// enough that a few events stuck on a bad key or a dead shard do not starve the
	// rest, few enough that an outage is probed gently.
	retryWorkers = 4
	// parkAttemptTimeout bounds one produce to the parked topic.
	parkAttemptTimeout = 15 * time.Second
)

// DefaultParkPolicy is used when none is configured.
var DefaultParkPolicy = durable.ParkPolicy{RejectedAttempts: 3, After: 15 * time.Minute}

// WithParker lets an owed write that can never succeed be parked on a durable
// topic instead of holding the commit point forever. Without one the consumer
// keeps retrying (the Phase 2/3 behaviour).
func (c *Consumer) WithParker(p durable.Parker, pol durable.ParkPolicy) *Consumer {
	c.parker, c.park = p, pol
	return c
}

// attemptDeferred is one re-attempt of a deferred event. It reports whether the
// event is finished: durable in Redis, or the remainder parked.
func (c *Consumer) attemptDeferred(ctx context.Context, j *durable.Job[*prepared]) bool {
	p := j.Data
	err := c.persist(ctx, p, j.Attempts >= 2)
	if err == nil {
		c.recovered(p, j.Attempts, j.Enqueued)
		return true
	}
	if ctx.Err() != nil && c.runCtx.Err() != nil {
		return false // shutting down
	}
	metrics.FanoutRetriesTotal.Inc()
	// Logged on the first failure and then at doubling intervals, so a long
	// outage leaves a readable trail instead of one line per probe.
	if j.Attempts&(j.Attempts-1) == 0 {
		c.log.Error("replay outbox write still failing; retrying without committing the offset",
			"attempt", j.Attempts, "type", p.typ, "eventId", p.eventID, "owed", owed(p.pending),
			"waiting", time.Since(j.Enqueued).Round(time.Millisecond), "err", err)
	}
	if c.tryPark(j) {
		c.recovered(p, j.Attempts, j.Enqueued)
		return true
	}
	return false
}

// tryPark parks the owed recipients the policy gives up on. It reports whether
// that finished the event (nothing is owed any more).
//
// A recipient is parked only after the record carrying its write has been
// durably produced; until then it stays owed and the offset stays held. Parking
// is therefore a way of making the write durable somewhere else, never a way of
// dropping it.
func (c *Consumer) tryPark(j *durable.Job[*prepared]) bool {
	if c.parker == nil {
		return false
	}
	p := j.Data
	healthy := p.hadSuccess || time.Since(time.Unix(0, c.lastOK.Load())) < healthyWindow
	age := time.Since(j.Enqueued)
	sel := c.park.Select(age, healthy, flatten(p.pending), p.refusals)
	if len(sel) == 0 {
		return false
	}
	reason := c.park.Reason(age, healthy)
	pctx, cancel := context.WithTimeout(c.runCtx, parkAttemptTimeout)
	defer cancel()
	err := c.parker.Park(pctx, durable.Record{
		ParkedAt: time.Now().UTC(), Reason: reason, Attempts: j.Attempts,
		Topic: j.Entry.Topic(), Partition: j.Entry.Partition(), Offset: j.Entry.Offset(),
		EventID: p.eventID, Type: p.typ, ScoreMs: p.score, Outbox: p.outbox, Recipients: sel,
	})
	if err != nil {
		if c.runCtx.Err() != nil {
			return false // shutting down: not a parking failure
		}
		metrics.FanoutParkFailuresTotal.Inc()
		c.log.Error("parking an owed replay-outbox write failed; it stays owed and the offset stays held",
			"type", p.typ, "eventId", p.eventID, "recipients", len(sel), "reason", reason, "err", err)
		return false
	}
	metrics.FanoutParkedRecipientsTotal.WithLabelValues(reason).Add(float64(len(sel)))
	c.log.Error("replay-outbox write parked for redrive: these recipients will not see this event on reconnect until it is redriven",
		"type", p.typ, "eventId", p.eventID, "recipients", len(sel), "reason", reason,
		"topic", j.Entry.Topic(), "partition", j.Entry.Partition(), "offset", j.Entry.Offset(), "attempts", j.Attempts)
	p.pending = without(p.pending, sel)
	return len(p.pending) == 0
}

func flatten(chunks [][]string) []string {
	var out []string
	for _, ch := range chunks {
		out = append(out, ch...)
	}
	return out
}

func owed(chunks [][]string) int {
	n := 0
	for _, ch := range chunks {
		n += len(ch)
	}
	return n
}

// without returns chunks minus the users in drop, re-chunked.
func without(chunks [][]string, drop []string) [][]string {
	gone := make(map[string]struct{}, len(drop))
	for _, u := range drop {
		gone[u] = struct{}{}
	}
	var keep []string
	for _, ch := range chunks {
		for _, u := range ch {
			if _, ok := gone[u]; !ok {
				keep = append(keep, u)
			}
		}
	}
	if len(keep) == 0 {
		return nil
	}
	return chunk(keep, outboxChunkSize)
}

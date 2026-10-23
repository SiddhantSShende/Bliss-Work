// Package durable is the machinery both Kafka→Redis delivery consumers share for
// getting an event's replay-outbox copy durable before its offset moves:
//
//   - Tracker  — the commit watermark: an offset is committed only when every
//     earlier record of its partition is finished.
//   - Retrier  — a bounded scheduler that re-attempts the writes that did not
//     succeed inline, each event on its own backoff, so one stuck event does not
//     hold up the others.
//   - Parker   — the terminal state for a write that cannot succeed: the owed
//     recipients are written to a Kafka topic (a durable store the gateway already
//     depends on), which is what lets the offset move without losing them.
//   - Redrive  — the operator path that replays parked records into Redis.
//
// Nothing here weakens at-least-once: an offset is released only after the data
// it stands for is either in the recipient's outbox or in the parked topic.
package durable

import (
	"context"
	"sync"

	"github.com/segmentio/kafka-go"
)

type partKey struct {
	topic     string
	partition int
}

// Entry is one fetched record's place in its partition's commit order.
type Entry struct {
	partKey
	offset int64
	done   bool
}

func (e *Entry) Topic() string  { return e.topic }
func (e *Entry) Partition() int { return e.partition }
func (e *Entry) Offset() int64  { return e.offset }

// ── The commit watermark ─────────────────────────────────────────────────────
//
// An offset may be committed only when EVERY earlier record of its partition is
// durable, because committing offset N tells the broker "everything before N is
// done". With live delivery decoupled from the replay-outbox write, records no
// longer finish in the order they were fetched: a record whose write had to be
// deferred is still pending while later ones complete. Tracker keeps each
// partition's records in fetch order and releases the commit point only across
// the leading run of finished ones.
//
// It holds coordinates only (topic, partition, offset), not payloads, so a long
// outage costs a few dozen bytes per waiting record.
type Tracker struct {
	mu    sync.Mutex
	parts map[partKey][]*Entry
	// outstanding counts records fetched but not yet committable: unfinished ones
	// plus finished ones stuck behind an unfinished predecessor. It is the bound on
	// memory and on how far the log can be consumed ahead of the commit point.
	outstanding int
	changed     chan struct{} // closed and replaced whenever outstanding falls
}

func NewTracker() *Tracker {
	return &Tracker{parts: make(map[partKey][]*Entry), changed: make(chan struct{})}
}

// Begin registers a fetched record. Records of a partition must be begun in
// fetch order.
func (t *Tracker) Begin(m kafka.Message) *Entry {
	e := &Entry{partKey: partKey{m.Topic, m.Partition}, offset: m.Offset}
	t.mu.Lock()
	t.parts[e.partKey] = append(t.parts[e.partKey], e)
	t.outstanding++
	t.mu.Unlock()
	return e
}

// Finish marks e durable and returns the record to commit, if its completion
// advanced its partition's watermark.
func (t *Tracker) Finish(e *Entry) (kafka.Message, bool) {
	t.mu.Lock()
	defer t.mu.Unlock()
	e.done = true
	q := t.parts[e.partKey]
	n := 0
	for n < len(q) && q[n].done {
		n++
	}
	if n == 0 {
		return kafka.Message{}, false
	}
	last := q[n-1]
	if n == len(q) {
		delete(t.parts, e.partKey)
	} else {
		t.parts[e.partKey] = q[n:]
	}
	t.outstanding -= n
	close(t.changed)
	t.changed = make(chan struct{})
	return kafka.Message{Topic: last.topic, Partition: last.partition, Offset: last.offset}, true
}

// Outstanding is the number of records fetched but not yet committable.
func (t *Tracker) Outstanding() int {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.outstanding
}

// WaitBelow blocks until fewer than limit records are outstanding. It returns
// false if ctx ended first.
func (t *Tracker) WaitBelow(ctx context.Context, limit int) bool {
	for {
		t.mu.Lock()
		if t.outstanding < limit {
			t.mu.Unlock()
			return true
		}
		ch := t.changed
		t.mu.Unlock()
		select {
		case <-ctx.Done():
			return false
		case <-ch:
		}
	}
}

package kafka

// A topic the broker rejects arrives from kafka-go as a PLAIN error for the whole
// WriteMessages call (writer.go: WriteMessages → partitions → return err), not as
// per-message WriteErrors. These tests pin how the poller attributes it.

import (
	"context"
	"errors"
	"net"
	"testing"

	"github.com/segmentio/kafka-go"

	"github.com/task-board/messaging-svc/internal/store"
)

// wholeCallWriter behaves like kafka-go for a missing topic: nothing is written
// and the call fails with one plain error naming no message.
type wholeCallWriter struct {
	missing map[string]bool
	err     error // returned instead when set (an outage)
	calls   [][]string
}

func (w *wholeCallWriter) WriteMessages(_ context.Context, msgs ...kafka.Message) error {
	topics := make([]string, len(msgs))
	for i, m := range msgs {
		topics[i] = m.Topic
	}
	w.calls = append(w.calls, topics)
	if w.err != nil {
		return w.err
	}
	for _, m := range msgs {
		if w.missing[m.Topic] {
			return kafka.UnknownTopicOrPartition
		}
	}
	return nil
}
func (w *wholeCallWriter) Close() error { return nil }

func rowsOn(topics ...string) ([]store.OutboxRow, []kafka.Message) {
	rows := make([]store.OutboxRow, len(topics))
	msgs := make([]kafka.Message, len(topics))
	for i, tp := range topics {
		rows[i] = store.OutboxRow{ID: string(rune('a' + i)), Topic: tp}
		msgs[i] = kafka.Message{Topic: tp}
	}
	return rows, msgs
}

func TestWriteRows_MissingTopicRowsAreFailedPerRowAndTheRestPublish(t *testing.T) {
	w := &wholeCallWriter{missing: map[string]bool{"gone": true}}
	p := &OutboxPoller{writer: w}
	rows, msgs := rowsOn("ok", "gone", "ok", "other", "gone")

	out := p.writeRows(context.Background(), rows, msgs)

	if out.BatchErr != nil {
		t.Fatalf("one bad topic made the whole batch fail: %v", out.BatchErr)
	}
	if len(out.Failed) != 2 {
		t.Fatalf("failed = %v, want exactly the two rows for the missing topic (b, e)", out.Failed)
	}
	for _, id := range []string{"b", "e"} {
		f, ok := out.Failed[id]
		if !ok || !f.Defer || !errors.Is(f.Err, kafka.UnknownTopicOrPartition) {
			t.Fatalf("row %s failure = %+v, want a deferred UnknownTopicOrPartition", id, f)
		}
	}
	// Healthy topics were written once each, in a call of their own.
	var sawOK, sawOther bool
	for _, c := range w.calls[1:] {
		switch c[0] {
		case "ok":
			sawOK = len(c) == 2
		case "other":
			sawOther = len(c) == 1
		}
	}
	if !sawOK || !sawOther {
		t.Fatalf("calls = %v; want the healthy topics written (ok x2, other x1)", w.calls)
	}
}

func TestWriteRows_SingleMissingTopicDefersEveryRowWithoutAskingTwice(t *testing.T) {
	w := &wholeCallWriter{missing: map[string]bool{"gone": true}}
	p := &OutboxPoller{writer: w}
	rows, msgs := rowsOn("gone", "gone")
	out := p.writeRows(context.Background(), rows, msgs)
	if out.BatchErr != nil || len(out.Failed) != 2 {
		t.Fatalf("outcome = %+v, want both rows failed per row", out)
	}
	if len(w.calls) != 1 {
		t.Fatalf("%d writes, want 1: the same set must not be sent again", len(w.calls))
	}
}

// A genuine outage stays a whole-batch failure (batch backoff, not row quarantine)
// and is not multiplied into one attempt per topic.
func TestWriteRows_OutageStaysAWholeBatchFailure(t *testing.T) {
	for _, cause := range []error{
		&net.OpError{Op: "dial", Err: errors.New("connection refused")},
		context.DeadlineExceeded,
	} {
		w := &wholeCallWriter{err: cause}
		p := &OutboxPoller{writer: w}
		rows, msgs := rowsOn("a", "b", "a")
		out := p.writeRows(context.Background(), rows, msgs)
		if !errors.Is(out.BatchErr, cause) || len(out.Failed) != 0 {
			t.Fatalf("%v classified as %+v, want BatchErr", cause, out)
		}
		if len(w.calls) != 1 {
			t.Fatalf("%v: %d writes, want 1", cause, len(w.calls))
		}
	}
}

// If a healthy topic then fails for a transport reason, nothing is attributed to
// rows: the batch is retried as a whole.
func TestWriteRows_TransportFailureAfterTopicRejectionIsAWholeBatchFailure(t *testing.T) {
	boom := errors.New("write tcp: broken pipe")
	w := &sequenceWriter{results: []error{kafka.UnknownTopicOrPartition, kafka.UnknownTopicOrPartition, boom}}
	p := &OutboxPoller{writer: w}
	rows, msgs := rowsOn("gone", "ok")
	out := p.writeRows(context.Background(), rows, msgs)
	if !errors.Is(out.BatchErr, boom) {
		t.Fatalf("outcome = %+v, want BatchErr %v", out, boom)
	}
}

type sequenceWriter struct {
	results []error
	n       int
}

func (w *sequenceWriter) WriteMessages(context.Context, ...kafka.Message) error {
	r := w.results[w.n]
	w.n++
	return r
}
func (w *sequenceWriter) Close() error { return nil }

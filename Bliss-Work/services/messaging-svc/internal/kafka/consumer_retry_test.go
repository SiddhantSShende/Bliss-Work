package kafka

import (
	"context"
	"io"
	"log/slog"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/testutil"
	dto "github.com/prometheus/client_model/go"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/messaging-svc/internal/metrics"
)

// A failed message must be retried in place, not skipped. Kafka keeps one offset
// per partition, so committing the NEXT message would carry the group past a
// failed one for good — a lost user.created, or an org.deleted that never purges.

func fastBackoff(t *testing.T) {
	t.Helper()
	oldBase, oldMax := handleRetryBackoff, maxHandleBackoff
	handleRetryBackoff, maxHandleBackoff = time.Millisecond, 2*time.Millisecond
	t.Cleanup(func() { handleRetryBackoff, maxHandleBackoff = oldBase, oldMax })
}

func quietLog() *slog.Logger { return slog.New(slog.NewTextHandler(io.Discard, nil)) }

var testMsg = kafka.Message{Topic: "auth.events", Partition: 3, Offset: 41}

func TestHandleWithRetry_CommitsAfterASuccessfulFirstAttempt(t *testing.T) {
	fastBackoff(t)
	calls := 0

	ok := handleWithRetry(context.Background(), quietLog(), "test", testMsg, func(context.Context) bool {
		calls++
		return true
	})

	if !ok || calls != 1 {
		t.Fatalf("ok=%v calls=%d, want true after exactly one call", ok, calls)
	}
}

func TestHandleWithRetry_RetriesInPlaceUntilItSucceeds(t *testing.T) {
	fastBackoff(t)
	calls := 0

	ok := handleWithRetry(context.Background(), quietLog(), "test", testMsg, func(context.Context) bool {
		calls++
		return calls == 3 // a transient failure, twice
	})

	if !ok || calls != 3 {
		t.Fatalf("ok=%v calls=%d, want true on the third attempt", ok, calls)
	}
}

// B-MSG-3: the helper used to give up after 8 attempts (~90s at production
// backoff) and report the offset safe to commit, so a database outage longer
// than that turned user.created / user.deactivated / org.deleted into a logged
// skip. A failure the handler calls retryable must be retried for as long as it
// takes, and never committed.
func TestHandleWithRetry_NeverGivesUpOnARetryableFailure(t *testing.T) {
	fastBackoff(t)
	const outage = 200 // far beyond the old 8-attempt cap
	calls := 0

	ok := handleWithRetry(context.Background(), quietLog(), "test", testMsg, func(context.Context) bool {
		calls++
		return calls > outage // the database comes back after `outage` failures
	})

	if !ok || calls != outage+1 {
		t.Fatalf("ok=%v calls=%d, want true on attempt %d: it must keep retrying, not commit past an unprocessed message", ok, calls, outage+1)
	}
}

func TestHandleWithRetry_LeavesTheMessageUncommittedWhenShutdownInterruptsARetry(t *testing.T) {
	fastBackoff(t)
	handleRetryBackoff = time.Hour // the retry pause is where shutdown lands
	ctx, cancel := context.WithCancel(context.Background())
	calls := 0

	done := make(chan bool, 1)
	go func() {
		done <- handleWithRetry(ctx, quietLog(), "test", testMsg, func(context.Context) bool {
			calls++
			cancel() // shutdown begins during the first failed attempt
			return false
		})
	}()

	select {
	case ok := <-done:
		if ok {
			t.Fatal("reported done on shutdown: the offset would be committed past a message that was never handled")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("did not return when the context ended")
	}
	if calls != 1 {
		t.Fatalf("calls = %d, want 1: no further attempt once shutting down", calls)
	}
}

// The processing-time and event-age histograms are observed once per event, when
// it is finished, retries included — and the head-of-line gauge is back to zero
// afterwards so an idle consumer never looks stuck.
func TestHandleWithRetry_RecordsLatencyAgeAndClearsHeadGauge(t *testing.T) {
	fastBackoff(t)
	const consumer = "metrics_probe"
	m := testMsg
	m.Time = time.Now().Add(-90 * time.Second)

	process := metrics.ConsumerProcessSeconds.WithLabelValues(consumer)
	before := histogramCount(t, process)
	ageBefore := histogramCount(t, metrics.ConsumerEventAgeSeconds.WithLabelValues(consumer))

	calls := 0
	var duringRetry float64
	ok := handleWithRetry(context.Background(), quietLog(), "metrics probe", m, func(context.Context) bool {
		calls++
		duringRetry = testutil.ToFloat64(metrics.ConsumerHeadEventAgeSeconds.WithLabelValues(consumer))
		return calls == 2
	})
	if !ok {
		t.Fatal("expected the event to finish")
	}
	if duringRetry < 89 {
		t.Fatalf("head-event age while working = %.1fs, want ≈90s (the event's age)", duringRetry)
	}
	if got := testutil.ToFloat64(metrics.ConsumerHeadEventAgeSeconds.WithLabelValues(consumer)); got != 0 {
		t.Fatalf("head-event age after finishing = %v, want 0", got)
	}
	if got := histogramCount(t, process); got != before+1 {
		t.Fatalf("process histogram count = %d, want one observation for the whole event (retries included)", got-before)
	}
	if got := histogramCount(t, metrics.ConsumerEventAgeSeconds.WithLabelValues(consumer)); got != ageBefore+1 {
		t.Fatalf("event-age histogram count = %d, want one observation", got-ageBefore)
	}
}

func TestHandleWithRetry_AnAbandonedEventIsNotRecordedAsProcessed(t *testing.T) {
	fastBackoff(t)
	const consumer = "abandoned_probe"
	ctx, cancel := context.WithCancel(context.Background())
	before := histogramCount(t, metrics.ConsumerProcessSeconds.WithLabelValues(consumer))
	ok := handleWithRetry(ctx, quietLog(), "abandoned probe", testMsg, func(context.Context) bool {
		cancel() // shutdown mid-retry
		return false
	})
	if ok {
		t.Fatal("must report not-done on shutdown")
	}
	if got := histogramCount(t, metrics.ConsumerProcessSeconds.WithLabelValues(consumer)); got != before {
		t.Fatal("an event that was never finished must not be observed as processed")
	}
}

func histogramCount(t *testing.T, o prometheus.Observer) uint64 {
	t.Helper()
	m := o.(prometheus.Metric)
	var out dto.Metric
	if err := m.Write(&out); err != nil {
		t.Fatalf("read histogram: %v", err)
	}
	return out.GetHistogram().GetSampleCount()
}

package kafka

// The outbox publisher end to end against a real Postgres and a fake broker:
// wake-on-commit latency, the polling fallback, per-row rejection, a bounded
// publish timeout and two publishers sharing one outbox. See
// consumer_handle_db_test.go for the opt-in harness.

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/messaging-svc/internal/store"
)

// fakeBroker records what was written and can be told how to fail.
type fakeBroker struct {
	mu      sync.Mutex
	written map[string]int // outbox row id (message key suffix) → times written
	byValue map[string]int
	fail    func(msgs []kafka.Message) error
	got     chan string
}

func newFakeBroker() *fakeBroker {
	return &fakeBroker{byValue: map[string]int{}, got: make(chan string, 4096)}
}

func (b *fakeBroker) WriteMessages(ctx context.Context, msgs ...kafka.Message) error {
	if b.fail != nil {
		if err := b.fail(msgs); err != nil {
			return err
		}
	}
	b.mu.Lock()
	for _, m := range msgs {
		b.byValue[string(m.Value)]++
	}
	b.mu.Unlock()
	for _, m := range msgs {
		select {
		case b.got <- string(m.Value):
		default:
		}
	}
	return nil
}
func (b *fakeBroker) Close() error { return nil }

func (b *fakeBroker) count(value string) int {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.byValue[value]
}

func clearOutbox(t *testing.T, pool *pgxpool.Pool) {
	t.Helper()
	if err := bypassExec(context.Background(), pool,
		`UPDATE outbox SET published_at = now() WHERE published_at IS NULL AND dead_lettered_at IS NULL`); err != nil {
		t.Fatalf("clear outbox: %v", err)
	}
}

// insertEvent commits one outbox row whose payload is a unique marker.
func insertEvent(t *testing.T, pool *pgxpool.Pool, marker string) {
	t.Helper()
	if err := bypassExec(context.Background(), pool,
		`INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, 'messaging.events.v1', 'k', $2::jsonb)`,
		uuid.Must(uuid.NewV7()).String(), fmt.Sprintf(`{"marker":%q}`, marker)); err != nil {
		t.Fatalf("insert outbox: %v", err)
	}
}

func marker(m string) string { return fmt.Sprintf(`{"marker": %q}`, m) } // jsonb normalises spacing

func waitFor(t *testing.T, b *fakeBroker, value string, within time.Duration) time.Duration {
	t.Helper()
	start := time.Now()
	deadline := time.After(within)
	for {
		select {
		case v := <-b.got:
			if v == value {
				return time.Since(start)
			}
		case <-deadline:
			t.Fatalf("event %s not published within %v", value, within)
		}
	}
}

// The point of the change: with the safety-net timer effectively disabled (an
// hour), a committed row still reaches the broker immediately.
func TestPoller_WakesOnCommitWithoutWaitingForTheTimer(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	broker := newFakeBroker()
	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: time.Hour, Listen: true})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)
	time.Sleep(300 * time.Millisecond) // let LISTEN establish

	m := "wake-" + uuid.NewString()
	insertEvent(t, verify, m)
	took := waitFor(t, broker, marker(m), 2*time.Second)
	t.Logf("commit → published: %v (timer was set to 1h)", took)
	if took > 500*time.Millisecond {
		t.Fatalf("took %v: the wake-up did not drive publication", took)
	}
}

// Notifications are hints: with LISTEN switched off, the timer alone still
// publishes everything.
func TestPoller_TimerAloneStillPublishes_WhenListeningIsOff(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	broker := newFakeBroker()
	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: 40 * time.Millisecond, Listen: false})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)

	m := "poll-" + uuid.NewString()
	insertEvent(t, verify, m)
	waitFor(t, broker, marker(m), 3*time.Second)
}

// A row that was committed BEFORE the publisher started (a restart, or a
// notification lost while it was down) is found on startup.
func TestPoller_PublishesBacklogFoundAtStartup(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	var ms []string
	for i := 0; i < 3; i++ {
		m := fmt.Sprintf("backlog-%d-%s", i, uuid.NewString())
		ms = append(ms, m)
		insertEvent(t, verify, m)
	}
	broker := newFakeBroker()
	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: time.Hour, Listen: true})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)
	for _, m := range ms {
		waitFor(t, broker, marker(m), 3*time.Second) // via the listener's initial wake-up
	}
}

// Kafka accepts some rows of a batch and rejects one: the rest go out at once and
// the rejected row is retried, not dropped and not blocking.
func TestPoller_OneRejectedRowDoesNotBlockTheOthers(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	good1, bad, good2 := "g1-"+uuid.NewString(), "bad-"+uuid.NewString(), "g2-"+uuid.NewString()
	for _, m := range []string{good1, bad, good2} {
		insertEvent(t, verify, m)
	}
	broker := newFakeBroker()
	var rejecting sync.Mutex
	rejectBad := true
	broker.fail = func(msgs []kafka.Message) error {
		rejecting.Lock()
		defer rejecting.Unlock()
		if !rejectBad {
			return nil
		}
		we := make(kafka.WriteErrors, len(msgs))
		any := false
		for i, m := range msgs {
			if string(m.Value) == marker(bad) {
				we[i] = kafka.UnknownTopicOrPartition
				any = true
			}
		}
		if !any {
			return nil
		}
		// kafka-go writes the accepted messages and reports the rest per message.
		broker.mu.Lock()
		for i, m := range msgs {
			if we[i] == nil {
				broker.byValue[string(m.Value)]++
			}
		}
		broker.mu.Unlock()
		for i, m := range msgs {
			if we[i] == nil {
				broker.got <- string(m.Value)
			}
		}
		return we
	}
	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: 30 * time.Millisecond, Listen: false})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)

	waitFor(t, broker, marker(good1), 3*time.Second)
	waitFor(t, broker, marker(good2), 3*time.Second)
	if broker.count(marker(bad)) != 0 {
		t.Fatal("the rejected row was reported as written")
	}

	// Cause cleared: it is still there and goes out (after its backoff elapses).
	rejecting.Lock()
	rejectBad = false
	rejecting.Unlock()
	if err := bypassExec(context.Background(), verify,
		`UPDATE outbox SET next_attempt_at = NULL WHERE payload->>'marker' = $1`, bad); err != nil {
		t.Fatal(err)
	}
	waitFor(t, broker, marker(bad), 3*time.Second)
	if n := broker.count(marker(good1)); n != 1 {
		t.Fatalf("a healthy row was published %d times", n)
	}
}

// A broker that never answers cannot hold the claim (and its row locks) beyond
// the publish deadline; the rows are intact and published once it recovers.
func TestPoller_PublishTimeoutBoundsTheClaimAndLosesNothing(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	old := publishTimeout
	publishTimeout = 80 * time.Millisecond
	t.Cleanup(func() { publishTimeout = old })

	m := "timeout-" + uuid.NewString()
	insertEvent(t, verify, m)
	broker := newFakeBroker()
	var hang sync.Mutex
	hung := true
	var calls int
	broker.fail = func([]kafka.Message) error {
		hang.Lock()
		defer hang.Unlock()
		calls++
		if hung {
			time.Sleep(publishTimeout + 20*time.Millisecond) // the writer honours ctx; model a deadline
			return context.DeadlineExceeded
		}
		return nil
	}
	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: 30 * time.Millisecond, Listen: false})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)

	time.Sleep(400 * time.Millisecond)
	hang.Lock()
	if calls < 2 {
		hang.Unlock()
		t.Fatalf("only %d publish attempts: a timed-out batch is not being retried", calls)
	}
	hung = false
	hang.Unlock()
	waitFor(t, broker, marker(m), 3*time.Second)
	if bypassQueryExists(t, verify, `SELECT EXISTS (SELECT 1 FROM outbox WHERE payload->>'marker' = $1 AND dead_lettered_at IS NOT NULL)`, m) {
		t.Fatal("a timed-out row was quarantined")
	}
}

// Two publisher replicas on one outbox: every event reaches the broker, and
// (barring a failed COMMIT) exactly once.
func TestPoller_TwoReplicasPublishEachEventOnce(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	broker := newFakeBroker() // both replicas share it, as they share Kafka
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	for i := 0; i < 2; i++ {
		go newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: 25 * time.Millisecond, Listen: true}).Run(ctx)
	}
	time.Sleep(300 * time.Millisecond)

	const n = 60
	var ms []string
	for i := 0; i < n; i++ {
		m := fmt.Sprintf("two-%d-%s", i, uuid.NewString())
		ms = append(ms, m)
		insertEvent(t, verify, m)
	}
	for _, m := range ms {
		waitFor(t, broker, marker(m), 5*time.Second)
	}
	time.Sleep(200 * time.Millisecond) // any duplicate would have landed by now
	for _, m := range ms {
		if c := broker.count(marker(m)); c != 1 {
			t.Fatalf("event %s published %d times by two replicas, want 1", m, c)
		}
	}
}

func TestOutcomeOfWrite_ClassifiesKafkaResults(t *testing.T) {
	rows := []store.OutboxRow{{ID: "a"}, {ID: "b"}, {ID: "c"}}
	if o := outcomeOfWrite(rows, nil); o.BatchErr != nil || len(o.Failed) != 0 {
		t.Fatalf("success classified as %+v", o)
	}
	partial := kafka.WriteErrors{nil, kafka.UnknownTopicOrPartition, nil}
	o := outcomeOfWrite(rows, partial)
	if o.BatchErr != nil || len(o.Failed) != 1 || o.Failed["b"].Err == nil || !o.Failed["b"].Defer {
		t.Fatalf("partial failure classified as %+v", o)
	}
	if o := outcomeOfWrite(rows, kafka.WriteErrors{nil, nil, nil}); o.BatchErr != nil || len(o.Failed) != 0 {
		t.Fatalf("all-nil WriteErrors classified as %+v", o)
	}
	for _, err := range []error{context.DeadlineExceeded, errors.New("dial tcp: connection refused"), kafka.WriteErrors{nil}} {
		if o := outcomeOfWrite(rows, err); o.BatchErr == nil || len(o.Failed) != 0 {
			t.Fatalf("%v classified as %+v, want a whole-batch failure", err, o)
		}
	}
}

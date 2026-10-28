package kafka

// The task-inbox projector's poison-event handling, against a real Postgres
// (same opt-in harness as consumer_handle_db_test.go).
//
// The incident these pin down: an assignee with no projected email made
// DeliverTaskAssignmentMail fail on every attempt, handleWithRetry retried it
// forever, and the partition behind it did not move for 21+ hours. The rules now:
// bounded retry for a failure about the EVENT, unbounded for infrastructure
// trouble, durable parking before any commit-past, and nothing dropped.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/prometheus/client_golang/prometheus/testutil"
	"github.com/segmentio/kafka-go"

	"github.com/task-board/messaging-svc/internal/metrics"
	"github.com/task-board/messaging-svc/internal/store"
)

// fastRetries shrinks the waits for the duration of a test.
func fastRetries(t *testing.T, attempts int) {
	t.Helper()
	oldB, oldM, oldA := handleRetryBackoff, maxHandleBackoff, taskProjectorMaxAttempts
	handleRetryBackoff, maxHandleBackoff, taskProjectorMaxAttempts = time.Millisecond, 2*time.Millisecond, attempts
	t.Cleanup(func() { handleRetryBackoff, maxHandleBackoff, taskProjectorMaxAttempts = oldB, oldM, oldA })
}

func newID() string { return uuid.Must(uuid.NewV7()).String() }

// seedUser inserts a user_projection row; email "" leaves it NULL.
func seedUser(t *testing.T, pool *pgxpool.Pool, org, user, email string) {
	t.Helper()
	if err := bypassExec(context.Background(), pool, `
		INSERT INTO user_projection (user_id, org_id, username, display_name, email)
		VALUES ($1, $2, $3, $3, NULLIF($4, ''))
		ON CONFLICT (user_id) DO UPDATE SET email = NULLIF($4, '')`,
		user, org, "u-"+user[:8], email); err != nil {
		t.Fatalf("seed user: %v", err)
	}
}

type assigned struct {
	org, task, assignee, sender, eventID string
	payload                              []byte
}

func newAssignment(t *testing.T) assigned {
	t.Helper()
	a := assigned{org: newID(), task: newID(), assignee: newID(), sender: newID(), eventID: newID()}
	a.payload, _ = json.Marshal(taskEvent{
		Type: typeTaskAssigned, EventID: a.eventID, OrgID: a.org, TaskID: a.task,
		AssigneeID: a.assignee, SenderID: a.sender, SenderUsername: "sender",
		Title: "secret task title", Description: "secret body",
		OccurredAt: time.Now().UTC().Format(time.RFC3339Nano),
	})
	return a
}

func msgAt(partition int, offset int64, value []byte) kafka.Message {
	return kafka.Message{Topic: "task.events.v1", Partition: partition, Offset: offset, Value: value, Time: time.Now()}
}

func inboxRowExists(t *testing.T, pool *pgxpool.Pool, a assigned) bool {
	return bypassQueryExists(t, pool,
		`SELECT EXISTS (SELECT 1 FROM inbox_items WHERE owner_user_id = $1 AND ref_id = $2)`, a.assignee, a.task)
}

func deadLetterCount(t *testing.T, pool *pgxpool.Pool, partition int, offset int64) int {
	t.Helper()
	var n int
	tx, _ := pool.Begin(context.Background())
	defer tx.Rollback(context.Background())
	_, _ = tx.Exec(context.Background(), `SELECT set_config('app.bypass_rls', 'on', true)`)
	if err := tx.QueryRow(context.Background(),
		`SELECT count(*) FROM consumer_dead_letters WHERE consumer = 'task_projector' AND kafka_partition = $1 AND kafka_offset = $2`,
		partition, offset).Scan(&n); err != nil {
		t.Fatalf("count dead letters: %v", err)
	}
	return n
}

func quarantined(reason string) float64 {
	return testutil.ToFloat64(metrics.ConsumerQuarantinedTotal.WithLabelValues("task_projector", reason))
}

func retries(class string) float64 {
	return testutil.ToFloat64(metrics.ConsumerRetriesTotal.WithLabelValues("task_projector", class))
}

// The motivating incident. The inbox row is projected, the mail record cannot be
// built, the event is retried a bounded number of times and then PARKED, and the
// offset becomes committable.
func TestProcess_MissingAssigneeEmail_ProjectsInboxThenParksAfterBoundedRetries(t *testing.T) {
	s, verify := handleTestStore(t)
	fastRetries(t, 3)
	c := &TaskProjectionConsumer{store: s, log: testLogger()}
	a := newAssignment(t)
	seedUser(t, verify, a.org, a.sender, "sender@example.test")
	seedUser(t, verify, a.org, a.assignee, "") // no email, as in prod
	m := msgAt(3, 1001, a.payload)
	before, beforeRetries := quarantined("retries_exhausted"), retries("event")

	if ok := c.process(context.Background(), m); !ok {
		t.Fatal("process() = false: a poison event still holds its partition")
	}
	if !inboxRowExists(t, verify, a) {
		t.Fatal("the inbox row was not projected although only the optional mail record was impossible")
	}
	if n := deadLetterCount(t, verify, 3, 1001); n != 1 {
		t.Fatalf("dead-letter rows = %d, want 1: the event must be parked before its offset is committed", n)
	}
	if got := quarantined("retries_exhausted") - before; got != 1 {
		t.Fatalf("quarantine counter moved by %v, want 1", got)
	}
	if got := retries("event") - beforeRetries; got != 3 {
		t.Fatalf("event-class retries = %v, want exactly the 3 attempts allowed", got)
	}
	if bypassQueryExists(t, verify,
		`SELECT EXISTS (SELECT 1 FROM consumed_events_inbox_tasks WHERE event_id = $1)`, a.eventID) {
		t.Fatal("a parked event was marked consumed; a re-drive would be skipped as a duplicate")
	}

	recs, err := s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 100)
	if err != nil {
		t.Fatalf("list: %v", err)
	}
	var found *store.DeadLetterRecord
	for i := range recs {
		if recs[i].Offset == 1001 && recs[i].Partition == 3 {
			found = &recs[i]
		}
	}
	if found == nil {
		t.Fatal("parked event not listed")
	}
	if found.Reason != "retries_exhausted" || found.Attempts != 3 || found.EventID != a.eventID || found.OrgID != a.org {
		t.Fatalf("parked metadata wrong: %+v", found.DeadLetter)
	}
	if string(found.Payload) != string(a.payload) {
		t.Fatal("the original event was not preserved byte for byte")
	}
}

// The poison event ahead of it must not stop the events behind it on the same
// partition.
func TestProcess_PoisonEventDoesNotBlockTheNextEvent(t *testing.T) {
	s, verify := handleTestStore(t)
	fastRetries(t, 2)
	c := &TaskProjectionConsumer{store: s, log: testLogger()}

	poison := newAssignment(t)
	seedUser(t, verify, poison.org, poison.sender, "s@example.test")
	seedUser(t, verify, poison.org, poison.assignee, "")

	good := newAssignment(t)
	seedUser(t, verify, good.org, good.sender, "s2@example.test")
	seedUser(t, verify, good.org, good.assignee, "a2@example.test")

	if !c.process(context.Background(), msgAt(7, 50, poison.payload)) {
		t.Fatal("poison event did not release the partition")
	}
	if !c.process(context.Background(), msgAt(7, 51, good.payload)) {
		t.Fatal("the following event was not processed")
	}
	if !inboxRowExists(t, verify, good) {
		t.Fatal("the event behind the poison event was never projected")
	}
	if deadLetterCount(t, verify, 7, 51) != 0 {
		t.Fatal("a healthy event was parked")
	}
}

// An outage says nothing about the event: it is retried for as long as it lasts
// and is never parked, however many attempts that takes.
func TestProcess_InfrastructureFailureIsRetriedForeverAndNeverParked(t *testing.T) {
	s, verify := handleTestStore(t)
	fastRetries(t, 2)
	c := &TaskProjectionConsumer{store: s, log: testLogger()}
	a := newAssignment(t)
	seedUser(t, verify, a.org, a.sender, "s@example.test")
	seedUser(t, verify, a.org, a.assignee, "a@example.test")
	failWritesTransiently(t, verify, "inbox_items") // SQLSTATE 40001
	beforeInfra := retries("infrastructure")

	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan bool, 1)
	go func() { done <- c.process(ctx, msgAt(2, 900, a.payload)) }()

	// Far more attempts than taskProjectorMaxAttempts.
	deadline := time.Now().Add(5 * time.Second)
	for retries("infrastructure")-beforeInfra < 10 && time.Now().Before(deadline) {
		time.Sleep(5 * time.Millisecond)
	}
	if got := retries("infrastructure") - beforeInfra; got < 10 {
		t.Fatalf("only %v infrastructure retries observed", got)
	}
	select {
	case <-done:
		t.Fatal("process() returned during an outage; the event was given up on")
	default:
	}
	cancel() // shutdown mid-retry
	if ok := <-done; ok {
		t.Fatal("process() = true after shutdown mid-retry; the offset would be committed past an unapplied event")
	}
	if deadLetterCount(t, verify, 2, 900) != 0 {
		t.Fatal("an event was parked because the database was unavailable")
	}
}

func TestProcess_MalformedAndPermanentEventsAreParkedNotDropped(t *testing.T) {
	s, verify := handleTestStore(t)
	fastRetries(t, 3)
	c := &TaskProjectionConsumer{store: s, log: testLogger()}

	if !c.process(context.Background(), msgAt(4, 70, []byte("{not json"))) {
		t.Fatal("malformed event held the partition")
	}
	if deadLetterCount(t, verify, 4, 70) != 1 {
		t.Fatal("malformed event was dropped without a durable record")
	}
	recs, _ := s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 1000)
	for _, r := range recs {
		if r.Partition == 4 && r.Offset == 70 {
			if r.Reason != "malformed" || r.OrgID != "" || len(r.Payload) != 0 {
				t.Fatalf("unparseable event should keep coordinates only: %+v", r.DeadLetter)
			}
		}
	}

	bad := newAssignment(t)
	bad.payload, _ = json.Marshal(taskEvent{Type: typeTaskAssigned, EventID: bad.eventID, OrgID: "not-a-uuid",
		TaskID: bad.task, AssigneeID: bad.assignee, SenderID: bad.sender, Title: "t",
		OccurredAt: time.Now().UTC().Format(time.RFC3339Nano)})
	before := quarantined("permanent_db")
	if !c.process(context.Background(), msgAt(4, 71, bad.payload)) {
		t.Fatal("permanently rejected event held the partition")
	}
	if deadLetterCount(t, verify, 4, 71) != 1 || quarantined("permanent_db")-before != 1 {
		t.Fatal("permanently rejected event was not parked and counted")
	}
}

// After the cause is fixed, the parked event re-applies and the mail record that
// was impossible before is created; the row is then closed.
func TestRedrive_AfterTheEmailIsBackfilled_AppliesAndResolves(t *testing.T) {
	s, verify := handleTestStore(t)
	fastRetries(t, 2)
	c := &TaskProjectionConsumer{store: s, log: testLogger()}
	a := newAssignment(t)
	seedUser(t, verify, a.org, a.sender, "s@example.test")
	seedUser(t, verify, a.org, a.assignee, "")
	if !c.process(context.Background(), msgAt(9, 5, a.payload)) {
		t.Fatal("setup: event not parked")
	}

	// Still broken: re-driving must fail and leave the row parked.
	if err := c.Reapply(context.Background(), a.payload); !errors.Is(err, store.ErrAssigneeEmailMissing) {
		t.Fatalf("Reapply before the fix = %v, want ErrAssigneeEmailMissing", err)
	}

	seedUser(t, verify, a.org, a.assignee, "backfilled@example.test") // auth-svc /users/reproject
	if err := c.Reapply(context.Background(), a.payload); err != nil {
		t.Fatalf("Reapply after the fix: %v", err)
	}
	if !bypassQueryExists(t, verify,
		`SELECT EXISTS (SELECT 1 FROM mail_messages WHERE external_message_id = $1)`, a.eventID) {
		t.Fatal("the assignment mail record was not created by the re-drive")
	}
	// Re-driving twice is harmless (idempotent upserts + external id uniqueness).
	if err := c.Reapply(context.Background(), a.payload); err != nil {
		t.Fatalf("second Reapply: %v", err)
	}

	recs, _ := s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 1000)
	var id string
	for _, r := range recs {
		if r.Partition == 9 && r.Offset == 5 {
			id = r.ID
		}
	}
	if id == "" {
		t.Fatal("parked row missing")
	}
	if err := s.ResolveDeadLetter(context.Background(), id, "redriven"); err != nil {
		t.Fatalf("resolve: %v", err)
	}
	if n, _ := s.CountUnresolvedDeadLetters(context.Background(), "task_projector"); n != 0 {
		// Other tests in the package may leave their own parked rows.
		recs, _ = s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 1000)
		for _, r := range recs {
			if r.Partition == 9 && r.Offset == 5 {
				t.Fatal("resolved row still listed as unresolved")
			}
		}
	}
}

func TestQuarantine_IsIdempotentPerSourceAndReopensAResolvedRow(t *testing.T) {
	s, verify := handleTestStore(t)
	d := store.DeadLetter{Consumer: "task_projector", Topic: "task.events.v1", Partition: 11, Offset: 123,
		OrgID: newID(), EventID: newID(), EventType: typeTaskAssigned, Reason: "retries_exhausted",
		Err: "boom", Attempts: 8, Payload: []byte(`{"x":1}`)}
	for i := 0; i < 2; i++ { // a crash between park and commit re-parks the same offset
		if err := s.QuarantineConsumerEvent(context.Background(), d); err != nil {
			t.Fatalf("quarantine #%d: %v", i, err)
		}
	}
	if n := deadLetterCount(t, verify, 11, 123); n != 1 {
		t.Fatalf("rows = %d, want 1", n)
	}
	recs, _ := s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 1000)
	for _, r := range recs {
		if r.Partition == 11 && r.Offset == 123 {
			_ = s.ResolveDeadLetter(context.Background(), r.ID, "test")
		}
	}
	if err := s.QuarantineConsumerEvent(context.Background(), d); err != nil {
		t.Fatalf("re-quarantine: %v", err)
	}
	reopened := false
	recs, _ = s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 1000)
	for _, r := range recs {
		reopened = reopened || (r.Partition == 11 && r.Offset == 123)
	}
	if !reopened {
		t.Fatal("quarantining a resolved source again did not reopen it")
	}

	// Same coordinates, different event (a recreated topic reuses offsets): the row
	// must describe the NEW event, not keep the old one's identity and payload.
	d2 := d
	d2.EventID, d2.OrgID, d2.Payload = newID(), newID(), []byte(`{"x":2}`)
	if err := s.QuarantineConsumerEvent(context.Background(), d2); err != nil {
		t.Fatalf("quarantine replacement: %v", err)
	}
	recs, _ = s.ListUnresolvedDeadLetters(context.Background(), "task_projector", 1000)
	for _, r := range recs {
		if r.Partition == 11 && r.Offset == 123 {
			if r.EventID != d2.EventID || r.OrgID != d2.OrgID || string(r.Payload) != `{"x":2}` {
				t.Fatalf("row kept the previous event's identity: %+v", r.DeadLetter)
			}
		}
	}
}

// ── pure: how failures are classified ────────────────────────────────────────

type timeoutErr struct{}

func (timeoutErr) Error() string   { return "i/o timeout" }
func (timeoutErr) Timeout() bool   { return true }
func (timeoutErr) Temporary() bool { return true }

var _ net.Error = timeoutErr{}

func TestIsInfrastructureError(t *testing.T) {
	pg := func(code string) error { return &pgconn.PgError{Code: code} }
	cases := []struct {
		name string
		err  error
		want bool
	}{
		{"nil", nil, false},
		{"context cancelled", context.Canceled, true},
		{"deadline", fmt.Errorf("wrap: %w", context.DeadlineExceeded), true},
		{"eof", io.ErrUnexpectedEOF, true},
		{"net timeout", timeoutErr{}, true},
		{"connection exception 08006", pg("08006"), true},
		{"serialization 40001", pg("40001"), true},
		{"deadlock 40P01", pg("40P01"), true},
		{"too many connections 53300", pg("53300"), true},
		{"admin shutdown 57P01", pg("57P01"), true},
		{"lock not available", pg("55P03"), true},
		{"undefined table (a deploy fixes it)", pg("42P01"), true},
		{"closed pool text", errors.New("closed pool"), true},
		{"invalid uuid 22P02 is about the event", pg("22P02"), false},
		{"foreign key 23503 is about the event", pg("23503"), false},
		{"unique violation is not an outage", pg("23505"), false},
		{"missing assignee email is about the event", fmt.Errorf("x: %w", store.ErrAssigneeEmailMissing), false},
		{"unknown error", errors.New("something else"), false},
	}
	for _, tc := range cases {
		if got := isInfrastructureError(tc.err); got != tc.want {
			t.Errorf("%s: isInfrastructureError = %v, want %v", tc.name, got, tc.want)
		}
	}
}

// An outage's retries must not use up the event's own allowance: after a long
// database outage the first failure that IS about the event still gets the full
// taskProjectorMaxAttempts tries before it is parked, instead of being parked at
// once because `attempts` already read in the hundreds.
func TestProcess_InfrastructureRetriesDoNotConsumeTheEventAllowance(t *testing.T) {
	s, verify := handleTestStore(t)
	const allowance = 3
	fastRetries(t, allowance)
	c := &TaskProjectionConsumer{store: s, log: testLogger()}
	a := newAssignment(t)
	seedUser(t, verify, a.org, a.sender, "s@example.test")
	seedUser(t, verify, a.org, a.assignee, "") // once the outage ends the event itself is the problem
	drop := failWritesTransiently(t, verify, "inbox_items")
	beforeInfra, beforeEvent := retries("infrastructure"), retries("event")

	done := make(chan bool, 1)
	go func() { done <- c.process(context.Background(), msgAt(5, 4242, a.payload)) }()

	deadline := time.Now().Add(5 * time.Second)
	for retries("infrastructure")-beforeInfra < 2*allowance+1 && time.Now().Before(deadline) {
		time.Sleep(2 * time.Millisecond)
	}
	if got := retries("infrastructure") - beforeInfra; got < 2*allowance+1 {
		t.Fatalf("only %v infrastructure retries observed", got)
	}
	drop() // the outage ends; the event now fails for its own reasons

	if ok := <-done; !ok {
		t.Fatal("process() = false: the event was never parked")
	}
	if got := retries("event") - beforeEvent; got != allowance {
		t.Fatalf("event-class attempts = %v, want the full allowance of %d (it was parked early, "+
			"on infrastructure retries it should not have been charged for)", got, allowance)
	}
	if deadLetterCount(t, verify, 5, 4242) != 1 {
		t.Fatal("the event was not parked after exhausting its own allowance")
	}
}

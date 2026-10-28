package kafka

// End to end: an outbox row bound for a topic that does not exist, claimed in the
// same batch as healthy rows. See outbox_topic_rejection_test.go for why kafka-go
// reports this as a whole-call error. The fake-writer test needs only Postgres;
// the real-broker one also needs MESSAGING_TEST_KAFKA_BROKERS (a broker with topic
// auto-creation OFF, like production), e.g. 127.0.0.1:19092.

import (
	"context"
	"fmt"
	"net"
	"os"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/segmentio/kafka-go"
)

func insertEventOn(t *testing.T, pool *pgxpool.Pool, topic, marker string) string {
	t.Helper()
	id := uuid.Must(uuid.NewV7()).String()
	if err := bypassExec(context.Background(), pool,
		`INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, 'k', $3::jsonb)`,
		id, topic, fmt.Sprintf(`{"marker":%q}`, marker)); err != nil {
		t.Fatalf("insert outbox: %v", err)
	}
	return id
}

type rowState struct {
	published            bool
	attempts, rejections int
	err                  string
}

func readRow(t *testing.T, pool *pgxpool.Pool, id string) rowState {
	t.Helper()
	var st rowState
	var e *string
	if err := pool.QueryRow(context.Background(),
		`SELECT published_at IS NOT NULL, publish_attempts, row_rejections, publish_error FROM outbox WHERE id = $1`, id).
		Scan(&st.published, &st.attempts, &st.rejections, &e); err != nil {
		t.Fatalf("read row: %v", err)
	}
	if e != nil {
		st.err = *e
	}
	return st
}

func waitPublished(t *testing.T, pool *pgxpool.Pool, id string, within time.Duration) {
	t.Helper()
	deadline := time.Now().Add(within)
	for time.Now().Before(deadline) {
		if readRow(t, pool, id).published {
			return
		}
		time.Sleep(25 * time.Millisecond)
	}
	t.Fatalf("outbox row %s not published within %v", id, within)
}

// Fake writer, plain whole-call error for the missing topic (what kafka-go does).
func TestPoller_MissingTopicRowDoesNotBlockHealthyRows_FakeWriter(t *testing.T) {
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)
	const missing = "no.such.topic"
	broker := newFakeBroker()
	var mu sync.Mutex
	broker.fail = func(msgs []kafka.Message) error {
		mu.Lock()
		defer mu.Unlock()
		for _, m := range msgs {
			if m.Topic == missing {
				return kafka.UnknownTopicOrPartition // nothing written, whole call
			}
		}
		return nil
	}
	m1, mb, m2 := "h1-"+uuid.NewString(), "bad-"+uuid.NewString(), "h2-"+uuid.NewString()
	id1 := insertEventOn(t, verify, "messaging.events.v1", m1)
	idBad := insertEventOn(t, verify, missing, mb) // sits between the healthy rows
	id2 := insertEventOn(t, verify, "messaging.events.v1", m2)

	p := newOutboxPoller(s, broker, nil, testLogger(), OutboxOptions{PollInterval: 30 * time.Millisecond})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)

	waitPublished(t, verify, id1, 3*time.Second)
	waitPublished(t, verify, id2, 3*time.Second)
	cancel()
	time.Sleep(100 * time.Millisecond)

	bad := readRow(t, verify, idBad)
	if bad.published || bad.rejections < 1 || bad.attempts < 1 || bad.err == "" {
		t.Fatalf("bad row = %+v, want unpublished with per-row rejection bookkeeping", bad)
	}
	if broker.count(marker(mb)) != 0 {
		t.Fatal("the missing-topic row was reported as written")
	}
	_ = bypassExec(context.Background(), verify, `UPDATE outbox SET published_at = now() WHERE id = $1`, idBad)
}

// The real client against a real broker with auto-creation off.
func TestPoller_MissingTopicRowDoesNotBlockHealthyRows_RealKafka(t *testing.T) {
	brokers := os.Getenv("MESSAGING_TEST_KAFKA_BROKERS")
	if brokers == "" {
		t.Skip("MESSAGING_TEST_KAFKA_BROKERS not set (e.g. 127.0.0.1:19092)")
	}
	addrs := strings.Split(brokers, ",")
	s, verify := handleTestStore(t)
	clearOutbox(t, verify)

	suffix := uuid.NewString()[:8]
	goodA, goodB := "d1.good.a."+suffix, "d1.good.b."+suffix
	missing := "d1.missing." + suffix
	createTopics(t, addrs[0], goodA, goodB)

	ma1, mb1, mbad, ma2 := "a1-"+suffix, "b1-"+suffix, "bad-"+suffix, "a2-"+suffix
	idA1 := insertEventOn(t, verify, goodA, ma1)
	idBad := insertEventOn(t, verify, missing, mbad)
	idB1 := insertEventOn(t, verify, goodB, mb1)
	idA2 := insertEventOn(t, verify, goodA, ma2)

	p := NewOutboxPoller(s, addrs, testLogger(), OutboxOptions{PollInterval: 50 * time.Millisecond})
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go p.Run(ctx)

	for _, id := range []string{idA1, idB1, idA2} {
		waitPublished(t, verify, id, 15*time.Second)
	}
	// Let the poller retry the bad row at least once more, then stop it.
	time.Sleep(500 * time.Millisecond)
	cancel()
	time.Sleep(200 * time.Millisecond)

	bad := readRow(t, verify, idBad)
	if bad.published {
		t.Fatal("a row for a non-existent topic was marked published")
	}
	if bad.rejections < 1 || bad.attempts < 1 {
		t.Fatalf("bad row = %+v, want per-row rejection bookkeeping", bad)
	}
	if !strings.Contains(strings.ToLower(bad.err), "unknown topic") {
		t.Fatalf("bad row error = %q, want the broker's unknown topic error", bad.err)
	}
	// The healthy rows really are on the broker.
	if got := readTopic(t, addrs, goodA, 2); !(contains(got, ma1) && contains(got, ma2)) {
		t.Fatalf("%s holds %v, want %s and %s", goodA, got, ma1, ma2)
	}
	if got := readTopic(t, addrs, goodB, 1); !contains(got, mb1) {
		t.Fatalf("%s holds %v, want %s", goodB, got, mb1)
	}
	_ = bypassExec(context.Background(), verify, `UPDATE outbox SET published_at = now() WHERE id = $1`, idBad)
}

func createTopics(t *testing.T, addr string, names ...string) {
	t.Helper()
	conn, err := kafka.Dial("tcp", addr)
	if err != nil {
		t.Fatalf("dial kafka: %v", err)
	}
	defer conn.Close()
	ctrl, err := conn.Controller()
	if err != nil {
		t.Fatalf("controller: %v", err)
	}
	cc, err := kafka.Dial("tcp", net.JoinHostPort(ctrl.Host, strconv.Itoa(ctrl.Port)))
	if err != nil {
		t.Fatalf("dial controller: %v", err)
	}
	defer cc.Close()
	var cfgs []kafka.TopicConfig
	for _, n := range names {
		cfgs = append(cfgs, kafka.TopicConfig{Topic: n, NumPartitions: 1, ReplicationFactor: 1})
	}
	if err := cc.CreateTopics(cfgs...); err != nil {
		t.Fatalf("create topics: %v", err)
	}
	time.Sleep(500 * time.Millisecond) // metadata propagation
}

func readTopic(t *testing.T, addrs []string, topic string, want int) []string {
	t.Helper()
	conn, err := kafka.DialLeader(context.Background(), "tcp", addrs[0], topic, 0)
	if err != nil {
		t.Fatalf("dial leader for %s: %v", topic, err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
	if _, err := conn.Seek(0, kafka.SeekStart); err != nil {
		t.Fatalf("seek: %v", err)
	}
	batch := conn.ReadBatch(1, 1<<20)
	defer batch.Close()
	var out []string
	for len(out) < want {
		m, err := batch.ReadMessage()
		if err != nil {
			break
		}
		out = append(out, string(m.Value))
	}
	return out
}

func contains(vals []string, marker string) bool {
	for _, v := range vals {
		if strings.Contains(v, marker) {
			return true
		}
	}
	return false
}

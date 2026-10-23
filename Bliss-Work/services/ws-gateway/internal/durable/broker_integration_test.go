package durable_test

// BROKER + REDIS INTEGRATION. Skipped unless a scratch Kafka broker is reachable
// at WS_GATEWAY_TEST_KAFKA_BROKERS (and a scratch Redis at
// WS_GATEWAY_TEST_REDIS_URL, default 127.0.0.1:16379). Each test makes its own
// uniquely named topic and touches no consumer group.

import (
	"context"
	"fmt"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/segmentio/kafka-go"

	"github.com/task-board/ws-gateway/internal/durable"
	"github.com/task-board/ws-gateway/internal/store"
)

func testBroker(t *testing.T) []string {
	t.Helper()
	b := os.Getenv("WS_GATEWAY_TEST_KAFKA_BROKERS")
	if b == "" {
		t.Skip("WS_GATEWAY_TEST_KAFKA_BROKERS not set")
	}
	brokers := strings.Split(b, ",")
	conn, err := kafka.DialContext(context.Background(), "tcp", brokers[0])
	if err != nil {
		t.Skipf("broker unreachable: %v", err)
	}
	_ = conn.Close()
	return brokers
}

func makeTopic(t *testing.T, brokers []string, partitions int) string {
	t.Helper()
	name := fmt.Sprintf("p4-parked-%d", time.Now().UnixNano())
	conn, err := kafka.Dial("tcp", brokers[0])
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	ctrl, err := conn.Controller()
	if err != nil {
		t.Fatal(err)
	}
	cc, err := kafka.Dial("tcp", fmt.Sprintf("%s:%d", ctrl.Host, ctrl.Port))
	if err != nil {
		t.Fatal(err)
	}
	defer cc.Close()
	if err := cc.CreateTopics(kafka.TopicConfig{Topic: name, NumPartitions: partitions, ReplicationFactor: 1}); err != nil {
		t.Fatal(err)
	}
	// Wait for metadata to settle so the first produce does not race leader election.
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		if ps, err := conn.ReadPartitions(name); err == nil && len(ps) == partitions {
			break
		}
		time.Sleep(100 * time.Millisecond)
	}
	return name
}

func testStoreForRedrive(t *testing.T) *store.Store {
	t.Helper()
	url := os.Getenv("WS_GATEWAY_TEST_REDIS_URL")
	if url == "" {
		url = "redis://127.0.0.1:16379/0"
	}
	st, err := store.New(url)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if err := st.Ping(ctx); err != nil {
		t.Skipf("test redis unreachable: %v", err)
	}
	t.Cleanup(func() { _ = st.Close() })
	return st
}

func TestBroker_ParkThenRedrive_EndToEndAndIdempotent(t *testing.T) {
	brokers := testBroker(t)
	st := testStoreForRedrive(t)
	topic := makeTopic(t, brokers, 2)
	parker := durable.NewKafkaParker(brokers, topic)
	defer parker.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()

	run := time.Now().UnixNano()
	score := time.Now().UnixMilli()
	big := make([]string, 2600) // forces a split into two Kafka messages
	for i := range big {
		big[i] = fmt.Sprintf("u-rd-big-%d-%d", run, i)
	}
	records := []durable.Record{
		{Reason: durable.ReasonRejected, Attempts: 3, Topic: "src", Partition: 1, Offset: 7, EventID: "ev-a", Type: "channel.message.created",
			ScoreMs: score, Outbox: []byte(`{"eventId":"ev-a"}`), Recipients: []string{fmt.Sprintf("u-rd-1-%d", run), fmt.Sprintf("u-rd-2-%d", run)}},
		{Reason: durable.ReasonTimeout, Attempts: 40, Topic: "src", Partition: 1, Offset: 8, EventID: "ev-b", Type: "channel.message.created",
			ScoreMs: score + 1, Outbox: []byte(`{"eventId":"ev-b"}`), Recipients: big},
	}
	for _, r := range records {
		if err := parker.Park(ctx, r); err != nil {
			t.Fatalf("park %s: %v", r.EventID, err)
		}
	}

	redrive := func(apply bool) durable.RedriveStats {
		src, err := durable.OpenKafkaSource(ctx, brokers, topic)
		if err != nil {
			t.Fatal(err)
		}
		defer src.Close()
		stats, err := durable.Redrive(ctx, src, st, durable.RedriveOptions{Apply: apply})
		if err != nil {
			t.Fatalf("redrive: %v (%+v)", err, stats)
		}
		return stats
	}

	replay := func(user string) int {
		evs, _, err := st.Replay(ctx, user, 0)
		if err != nil {
			t.Fatal(err)
		}
		return len(evs)
	}

	// Dry run: reads everything, writes nothing.
	dry := redrive(false)
	if dry.Records != 3 || dry.Recipients != 2602 || dry.Written != 2602 {
		t.Fatalf("dry run stats %+v (3 messages: 1 + 2 halves of the split record)", dry)
	}
	if replay(records[0].Recipients[0]) != 0 {
		t.Fatal("a dry run wrote to Redis")
	}

	applied := redrive(true)
	if applied.Failed != 0 || applied.Written != 2602 {
		t.Fatalf("apply stats %+v", applied)
	}
	if replay(records[0].Recipients[0]) != 1 || replay(big[0]) != 1 || replay(big[len(big)-1]) != 1 {
		t.Fatal("parked recipients were not written to their outbox")
	}

	// Redriving again changes nothing.
	redrive(true)
	if replay(records[0].Recipients[0]) != 1 || replay(big[2000]) != 1 {
		t.Fatal("a second redrive duplicated events")
	}
}

// Parking onto a topic that does not exist must FAIL — it is what keeps the
// offset held instead of letting a write vanish.
func TestBroker_ParkToMissingTopicFails(t *testing.T) {
	brokers := testBroker(t)
	parker := durable.NewKafkaParker(brokers, fmt.Sprintf("p4-no-such-topic-%d", time.Now().UnixNano()))
	defer parker.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	err := parker.Park(ctx, durable.Record{Reason: durable.ReasonRejected, EventID: "x", Outbox: []byte(`{}`), Recipients: []string{"u"}})
	if err == nil {
		t.Fatal("parking to a missing topic reported success; the offset would move with the write nowhere")
	}
}

package consumer

import (
	"context"
	"io"
	"log/slog"
	"os"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/segmentio/kafka-go"
)

// Opt-in: needs a real broker (KAFKA_TEST_BROKERS="host:9092"), with
// auto.create.topics.enable=false as in production — the condition under which
// a missing topic silently emptied the whole group's assignments.
func testBrokers(t *testing.T) []string {
	t.Helper()
	v := os.Getenv("KAFKA_TEST_BROKERS")
	if v == "" {
		t.Skip("KAFKA_TEST_BROKERS not set")
	}
	return strings.Split(v, ",")
}

func TestResolveSubscriptionAgainstARealBroker(t *testing.T) {
	brokers := testBrokers(t)
	existing, err := brokerTopics(context.Background(), brokers)
	if err != nil || len(existing) == 0 {
		t.Fatalf("cannot list topics: %v (%d)", err, len(existing))
	}
	var real string
	for name := range existing {
		if !strings.HasPrefix(name, "__") {
			real = name
			break
		}
	}
	const absent = "notification-svc-test-topic-that-does-not-exist"

	use, missing := resolveSubscription(brokers, []string{real, absent}, slog.New(slog.NewTextHandler(io.Discard, nil)))

	if len(use) != 1 || use[0] != real {
		t.Fatalf("use = %v, want only %q", use, real)
	}
	if len(missing) != 1 || missing[0] != absent {
		t.Fatalf("missing = %v, want only %q", missing, absent)
	}
}

func TestWatcherRestartsOnceAMissingTopicAppears(t *testing.T) {
	brokers := testBrokers(t)
	name := "notification-svc-watch-" + time.Now().Format("150405")

	var stopped atomic.Bool
	c := &Consumer{
		log:           slog.New(slog.NewTextHandler(io.Discard, nil)),
		stop:          func() { stopped.Store(true) },
		brokers:       brokers,
		missingTopics: []string{name},
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := make(chan struct{})
	go func() { c.watchMissingTopics(ctx); close(done) }()

	// Not created yet: one recheck interval must pass without a stop.
	time.Sleep(missingTopicRecheck + 3*time.Second)
	if stopped.Load() {
		t.Fatal("stopped before the topic existed")
	}

	conn, err := kafka.Dial("tcp", brokers[0])
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.CreateTopics(kafka.TopicConfig{Topic: name, NumPartitions: 1, ReplicationFactor: 1}); err != nil {
		t.Fatal(err)
	}

	select {
	case <-done:
	case <-time.After(missingTopicRecheck + 10*time.Second):
		t.Fatal("watcher did not notice the new topic")
	}
	if !stopped.Load() {
		t.Fatal("watcher returned without calling stop")
	}
}

package main

import (
	"os"
	"strings"
	"testing"
)

// The consumers read KAFKA_CONSUMER_MAX_WAIT_MS themselves; this process must also say, once, at startup,
// what it ended up with. A source-level tripwire so the call is not lost in a refactor of main().
func TestMainLogsEffectiveMaxWait(t *testing.T) {
	src, err := os.ReadFile("main.go")
	if err != nil {
		t.Fatal(err)
	}
	if n := strings.Count(string(src), "kafkaauth.LogMaxWait("); n != 1 {
		t.Fatalf("main.go must call kafkaauth.LogMaxWait exactly once before it builds a consumer, found %d", n)
	}
	s := string(src)
	logAt, buildAt := strings.Index(s, "kafkaauth.LogMaxWait("), strings.Index(s, "router.NewConsumer(")
	if buildAt < 0 {
		t.Fatal("expected consumer constructor router.NewConsumer( in main.go; update this test with the refactor")
	}
	if logAt > buildAt {
		t.Fatal("LogMaxWait must run before the consumer is constructed")
	}
}

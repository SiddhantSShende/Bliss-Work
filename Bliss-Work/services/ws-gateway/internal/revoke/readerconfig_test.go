package revoke

import (
	"testing"
	"time"

	"github.com/task-board/shared-kafkaauth"
)

// The reader a consumer is built with must carry the operator's MaxWait, and
// the idle-poll default must be the measured 1 s — not kafka-go's own default.
func TestReaderConfigMaxWait(t *testing.T) {
	t.Setenv(kafkaauth.MaxWaitEnv, "")
	if got := readerConfig([]string{"b:9092"}, "n1").MaxWait; got != time.Second {
		t.Fatalf("default MaxWait = %v, want 1s", got)
	}
	t.Setenv(kafkaauth.MaxWaitEnv, "400")
	if got := readerConfig([]string{"b:9092"}, "n1").MaxWait; got != 400*time.Millisecond {
		t.Fatalf("MaxWait with %s=400 is %v, want 400ms", kafkaauth.MaxWaitEnv, got)
	}
	t.Setenv(kafkaauth.MaxWaitEnv, "not-a-number")
	if got := readerConfig([]string{"b:9092"}, "n1").MaxWait; got != time.Second {
		t.Fatalf("invalid value must fall back to the default, got %v", got)
	}
}

// MaxWait is a polling knob: nothing about delivery semantics may move with it.
func TestReaderConfigDeliverySemanticsUnchanged(t *testing.T) {
	c := readerConfig([]string{"b:9092"}, "n1")
	if c.MinBytes != 1 {
		t.Fatalf("MinBytes = %d; must stay 1 so a record is returned the moment it exists", c.MinBytes)
	}
	if c.GroupID != "ws-gateway-session-revoke-n1" || c.Topic != Topic {
		t.Fatalf("group/topic changed: %q %q", c.GroupID, c.Topic)
	}
}
